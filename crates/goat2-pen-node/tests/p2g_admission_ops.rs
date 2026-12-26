//! Admission operations on an unbound mesh, comparing Rust with Go `pen/` at revision
//! `2b747c0bf5`. The recorded home, request lines and Go answers are replayed with the same
//! PID mask, including errors and the first line of both pending watches.
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;

use common::*;
use goat2_pen_node::account::{AccountLane, AccountOptions};
use goat2_pen_node::membership::{MembershipLane, MembershipOptions};
use goat2_pen_node::runtime::Daemon;
use goat2_pen_node::runtime::ports::{LinkDriver, RelayPlan};
use goat2_pen_node::{Core, Install, Lane};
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

fn mask(b: &[u8], key: &str) -> String {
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
    String::from_utf8(out).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admission_ops_answer_as_go_does_on_an_unbound_mesh() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let recorded: serde_json::Value =
        serde_json::from_str(include_str!("go_recorded/p2g_admission_ops.json")).unwrap();
    let r = tempfile::Builder::new()
        .prefix("p2g-rs-")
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
    // the lanes, with the account lane's membership handle set between the two installs
    let membership = MembershipLane::new(MembershipOptions::default());
    let account = AccountLane::new(AccountOptions::default());
    let mut opts = s.options();
    let (tx, rx) = tokio::sync::oneshot::channel();
    opts.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut d = Daemon::new(opts).unwrap();
    d.install(&membership).unwrap();
    d.install(&NoLinks).unwrap();
    account
        .hooks()
        .set_membership(membership.node().unwrap())
        .unwrap();
    d.install(&account).unwrap();
    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();
    let rsock = s.sock();
    let sig86 = "A".repeat(86);
    let lines: Vec<String> = vec![
        r#"{"op":"pending"}"#.into(),
        r#"{"op":"account.pending"}"#.into(),
        r#"{"op":"approve"}"#.into(),
        r#"{"op":"approve","subject":"abcdefgh"}"#.into(),
        r#"{"op":"account.approve","id":"ABCD EF01"}"#.into(),
        r#"{"op":"deny","subject":"x\"y"}"#.into(),
        r#"{"op":"deny","id":"abcdefgh"}"#.into(),
        r#"{"op":"account.deny","id":"abcdefgh"}"#.into(),
        r#"{"op":"account.qr.inspect"}"#.into(),
        r#"{"op":"account.qr.inspect","requestId":"r","joinChallenge":"c","newDevicePubKeyHash":"h"}"#.into(),
        r#"{"op":"account.qr.approve"}"#.into(),
        r#"{"op":"account.qr.approve","requestId":"r","joinChallenge":"c","verifyCode":"1","approverPhoneId":"p","approvedAtMs":1,"signature":"short"}"#.into(),
        format!(r#"{{"op":"account.qr.approve","requestId":"r","joinChallenge":"c","verifyCode":"1","approverPhoneId":"p","approvedAtMs":1,"signature":"{}"}}"#, "*".repeat(86)),
        format!(r#"{{"op":"account.qr.approve","requestId":"r","joinChallenge":"c","verifyCode":"1","approverPhoneId":"p","approvedAtMs":1,"signature":"{sig86}"}}"#),
        r#"{"op":"login-bind"}"#.into(),
        r#"{"op":"login-bind","caller":"remote"}"#.into(),
        r#"{"op":"account-unbind","caller":"remote"}"#.into(),
        r#"{"op":"pending.watch"}"#.into(),
        r#"{"op":"account.pending.watch"}"#.into(),
    ];
    let mut answers = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        assert_eq!(recorded["lines"][i], *line);
        let line = format!("{line}\n");
        let rs = call_verified(&rsock, line.as_bytes()).await;
        assert_eq!(mask(&rs, "pid"), recorded["answers"][i], "{line}");
        answers.push(String::from_utf8(rs).unwrap());
    }
    // what was compared: real answers
    assert_eq!(answers[0], "{\"pending\":null}\n");
    assert_eq!(answers[1], "{\"requests\":[]}\n");
    assert_eq!(
        answers[2],
        "{\"error\":\"give the request id (8 characters) or the full fingerprint (40)\"}\n"
    );
    assert_eq!(
        answers[9],
        "{\"error\":\"this mesh is not bound to an account\"}\n"
    );
    assert_eq!(
        answers[13],
        "{\"error\":\"qr_approval_timestamp_skew: approvedAtMs outside +/-60s window\"}\n"
    );
    assert_eq!(answers[14], "{\"error\":\"login-bind needs an account\"}\n");
    assert_eq!(answers[15], "{\"error\":\"remote_self_lockout_blocked\"}\n");
    assert_eq!(answers[17], "{\"requests\":[],\"t\":\"account-pending\"}\n");
    drop(task);
}
