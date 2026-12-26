//! Membership operations against a Rust node serving the home founded by Go `pen/` at revision
//! `2b747c0bf5`. Inputs, masked answers, daemon exit and remaining files are compared with the
//! recorded Go run; the Rust node also has to stop with the expected reason.
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use common::*;
use goat2_pen_node::membership::{MembershipLane, MembershipOptions};
use goat2_pen_node::runtime::ports::{LinkDriver, RelayPlan};
use goat2_pen_node::{Core, Install, Lane, StopReason};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;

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

/// Replaces the digits after each `"<key>":` with 0.
fn mask(b: &[u8], key: &str) -> Vec<u8> {
    let pat = format!("\"{key}\":");
    let (mut out, mut rest) = (Vec::new(), b);
    while let Some(i) = rest.windows(pat.len()).position(|w| w == pat.as_bytes()) {
        out.extend_from_slice(&rest[..i + pat.len()]);
        rest = &rest[i + pat.len()..];
        let n = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        out.push(b'0');
        rest = &rest[n..];
    }
    out.extend_from_slice(rest);
    out
}

fn norm(b: &[u8]) -> String {
    let b = mask(&mask(&mask(b, "pid"), "updatedAt"), "expiresAt");
    String::from_utf8(b).unwrap()
}

/// An invite answer with its (random) token replaced everywhere.
fn norm_invite(b: &[u8]) -> String {
    let v: serde_json::Value = serde_json::from_slice(b).unwrap();
    let tok = v["token"].as_str().unwrap();
    assert!(tok.starts_with("goat2pen1_"), "{tok}");
    norm(b).replace(tok, "TOKEN")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn membership_ops_answer_as_go_does() {
    let recorded: serde_json::Value =
        serde_json::from_str(include_str!("go_recorded/p2b_membership.json")).unwrap();
    let r = tempfile::Builder::new()
        .prefix("p2b-rs-")
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::create_dir_all(r.path().join("pen")).unwrap();
    std::fs::set_permissions(r.path().join("pen"), std::fs::Permissions::from_mode(0o700)).unwrap();
    for (name, contents) in recorded["home"].as_object().unwrap() {
        let path = r.path().join("pen").join(name);
        std::fs::write(&path, contents.as_str().unwrap()).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let home =
        Home::open_dir_with(ChannelTag::Release, &r.path().join("pen"), Some(r.path())).unwrap();
    let id = home.load_identity().unwrap().unwrap();
    let s = Scratch { dir: r, home, id };
    let lane = MembershipLane::new(MembershipOptions::default());
    let rust = start(&s, s.options(), &[&lane, &NoLinks]).await;
    let rsock = s.sock();
    let lines: &[&[u8]] = &[
        b"{\"op\":\"name\",\"name\":\"Bad Name\"}\n",
        b"{\"op\":\"name\",\"name\":\"t3node\"}\n",
        b"{\"op\":\"name\",\"name\":\"t3renamed\"}\n",
        b"{\"op\":\"owner\",\"ownerName\":\"\"}\n",
        b"{\"op\":\"owner\",\"ownerName\":\"T3 Owner\"}\n",
        b"{\"op\":\"owner\",\"ownerName\":\"New Owner\"}\n",
        b"{\"op\":\"revoke\",\"subject\":\"nope\"}\n",
        b"{\"op\":\"revoke\",\"subject\":\"nope\",\"compromised\":true}\n",
        b"{\"op\":\"push\"}\n",
        b"{\"op\":\"adopt\"}\n",
        b"{\"op\":\"join\",\"token\":\"garbage\"}\n",
        b"{\"op\":\"join\",\"token\":\"goat2pen1_AAAA\"}\n",
        b"{\"op\":\"lock\"}\n",
        b"{\"op\":\"lock\"}\n",
        b"{\"op\":\"reconnect\"}\n",
    ];
    let mut answers = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        assert_eq!(recorded["lines"][i], String::from_utf8_lossy(line).as_ref());
        let rs = call_verified(&rsock, line).await;
        assert_eq!(
            norm(&rs),
            recorded["answers"][i],
            "{}",
            String::from_utf8_lossy(line)
        );
        answers.push(String::from_utf8(rs).unwrap());
    }
    // what was compared: real answers, errors and successes both
    assert_eq!(
        answers[0],
        "{\"error\":\"invalid name \\\"Bad Name\\\"\"}\n"
    );
    assert!(
        answers[2].contains("\"name\":\"t3renamed\""),
        "{}",
        answers[2]
    );
    assert!(
        answers[5].contains("\"owner\":{\"ownerName\":\"New Owner\""),
        "{}",
        answers[5]
    );
    assert_eq!(answers[8], "{\"results\":null}\n");
    assert_eq!(answers[12], "{\"locked\":false,\"results\":null}\n");
    assert!(answers[14].starts_with("{\"nodeId\":"), "{}", answers[14]);
    // a revoke of this node itself
    let me = rust.core.keys().sign_pub.clone();
    let line = format!("{{\"op\":\"revoke\",\"subject\":\"{me}\"}}\n");
    assert_eq!(recorded["lines"][15], line);
    let rs = call_verified(&rsock, line.as_bytes()).await;
    assert_eq!(norm(&rs), recorded["answers"][15]);
    // Invitations mask the random token exactly as in the Go comparison.
    let line = b"{\"op\":\"invite\",\"ttlMs\":60000}\n";
    assert_eq!(
        recorded["lines"][16],
        String::from_utf8_lossy(line).as_ref()
    );
    let rs = call_verified(&rsock, line).await;
    assert_eq!(norm_invite(&rs), recorded["answers"][16]);
    // Leave must produce the recorded answer and stop both implementations.
    let line = b"{\"op\":\"leave\"}\n";
    assert_eq!(
        recorded["lines"][17],
        String::from_utf8_lossy(line).as_ref()
    );
    let rs = call_verified(&rsock, line).await;
    assert_eq!(String::from_utf8(rs).unwrap(), recorded["answers"][17]);
    assert_eq!(recorded["exit"], 0);
    let reason = tokio::time::timeout(WAIT, rust.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(reason, StopReason::Left);
    let listing = |root: &Path| {
        let mut v: Vec<String> = std::fs::read_dir(root.join("pen"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| {
                !matches!(
                    n.as_str(),
                    "daemon.log"
                        | "versions.json"
                        | "known_hosts"
                        | "state.lock"
                        | "daemon.lock"
                        | "pq-require"
                )
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        serde_json::json!(listing(s.dir.path())),
        recorded["listing"]
    );
}
