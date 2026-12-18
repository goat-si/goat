//! Lane P2-G across its parts, through a running daemon's control socket on a scratch home, against the Go login
//! service (`logintest`, a child on loopback that approves every sign-in): `account.login` with `wait` (device flow,
//! register, and the account binding D7a refuses), `account.logout` (every part's teardown, and the sign-in fence it
//! sets), `account.delete` (each step), and `entitlement.set` then `account.status`. No production service is reached.
#![cfg(unix)]

mod common;
#[path = "p2g_support.rs"]
mod p2g_support;

use std::path::Path;
use std::time::Duration;

use common::*;
use goat2_pen_node::account::client::{Client, Ctx, Sentinel};
use goat2_pen_node::account::{AccountLane, AccountOptions, LocalAccountState};
use zeroize::Zeroizing;

const SUB: &str = "p2g-flow";
const APPROVE: &str = "p2g-flow,flow@example.test";
const TIMEOUT: Duration = Duration::from_secs(30);

fn json(line: &str) -> serde_json::Value {
    serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}"))
}

async fn ask(sock: &Path, line: String) -> String {
    String::from_utf8(call_verified(sock, line.as_bytes()).await).unwrap()
}

/// An unsigned entitlement JWT with `claims` (the node reads claims, never signatures).
fn jwt(claims: &str) -> String {
    use base64::Engine as _;
    format!(
        "eyJhbGciOiJFZERTQSJ9.{}.sig",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims)
    )
}

/// (a) A signed-out solo node signs in with `wait`: the device flow and the register succeed, the local account state
/// is written, then the binding's account record is refused by D7a on the core and the node fails closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_with_wait_registers_then_d7a_refuses_the_binding() {
    let svc = p2g_support::LoginTest::start(&p2g_support::build_logintest(), Some(APPROVE));
    let home = scratch(&[]);
    let lane = AccountLane::new(AccountOptions::default());
    let node = start(&home, home.options(), &[&lane]).await;
    let sock = home.sock();
    let mesh = node.core.view().mesh_id.clone();
    assert!(!home.path("account_state.json").exists());

    let line = tokio::time::timeout(
        TIMEOUT,
        ask(
            &sock,
            format!(
                "{{\"op\":\"account.login\",\"provider\":\"google\",\"loginUrl\":\"{}\",\"wait\":true}}\n",
                svc.url
            ),
        ),
    )
    .await
    .expect("the sign-in answers");
    let v = json(&line);
    let err = v["error"]
        .as_str()
        .unwrap_or_else(|| panic!("want D7a's refusal, got a sign-in"));
    assert_eq!(
        err,
        "mesh: the mesh binds an account; goat2-pen-rust cannot honour it yet, run the Go goat2-pen on this home"
    );
    assert!(node.core.fail_closed().is_some(), "the node failed closed");
    // Written before the binding: the local account state (no entitlement: the service issues none) and the fence
    // file of the device login's start.
    let st = json(&std::fs::read_to_string(home.path("account_state.json")).unwrap());
    assert_eq!(st["accountId"], SUB);
    assert_eq!(st["loginUrl"], svc.url.as_str());
    assert_eq!(st["provider"], "google");
    assert!(!home.path("entitlement.token").exists());
    assert!(home.path("login-starts.json").exists());
    assert!(!home.path("account-signed-out").exists());
    // The register reached the service: the account's registry now offers this node's mesh with this node.
    let other = goat2_pen_proto::identity::PenIdentity::from_seeds([7; 32], [107; 32]).unwrap();
    let c = Client::new(&svc.url);
    let ctx = Ctx::background().with_timeout(TIMEOUT);
    let s = c.start(&ctx, Some(&other), "probe").await.unwrap();
    let tok = c.wait(&ctx, &other, &s).await.unwrap();
    let offered = tok.mesh.expect("the account's mesh is offered");
    assert_eq!(offered.mesh_id, mesh);
    let members = offered.members.unwrap_or_default();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].node_id, home.id.node_id());
    node.core.stop(goat2_pen_node::StopReason::Signal);
    let _ = node.task.await;
}

/// (b) A logout after a local sign-in: the local, joiner and admission teardowns all run (Go's result, no error), the
/// join status clears, and a device login started before it can no longer finish.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logout_runs_every_parts_teardown_and_fences_earlier_sign_ins() {
    let svc = p2g_support::LoginTest::start(&p2g_support::build_logintest(), None);
    let home = scratch(&[]);
    let lane = AccountLane::new(AccountOptions::default());
    let node = start(&home, home.options(), &[&lane]).await;
    let sock = home.sock();
    let acct = lane.node().unwrap();
    acct.set_local_account_state_now(Some(LocalAccountState {
        account_id: "acct-b".into(),
        login_url: svc.url.clone(),
        provider: "google".into(),
        entitlement_raw: Zeroizing::new(b"tok-b".to_vec()),
        ..LocalAccountState::default()
    }));
    acct.set_mesh_join_status(Some(goat2_pen_node::account::AccountMeshJoinStatus {
        state: "joining".into(),
        ..Default::default()
    }));
    assert_eq!(
        json(&ask(&sock, "{\"op\":\"account.status\"}\n".into()).await)["meshJoin"]["state"],
        "joining"
    );
    // A device login started (not completed) before the sign-out.
    let started = json(
        &ask(
            &sock,
            format!(
                "{{\"op\":\"account.login\",\"loginUrl\":\"{}\"}}\n",
                svc.url
            ),
        )
        .await,
    );
    let code = started["deviceCode"].as_str().unwrap().to_owned();

    let out = json(&ask(&sock, "{\"op\":\"account.logout\"}\n".into()).await);
    assert_eq!(out["signedOut"], true, "{out}");
    assert_eq!(out["hadAccount"], true);
    assert!(out.get("error").is_none());
    assert_eq!(out["account"]["signedIn"], false);
    assert!(
        out["account"].get("meshJoin").is_none(),
        "the joiner's status cleared: {out}"
    );
    assert!(!home.path("account_state.json").exists());
    assert!(!home.path("entitlement.token").exists());
    assert!(home.path("account-signed-out").exists());
    let fence = json(&std::fs::read_to_string(home.path("login-starts.json")).unwrap());
    assert_eq!(
        fence["codes"],
        serde_json::json!([]),
        "the joiner's sign-in fence"
    );

    let late = ask(
        &sock,
        format!(
            "{{\"op\":\"account.login.complete\",\"loginUrl\":\"{}\",\"deviceCode\":\"{code}\",\"interval\":1,\"expiresIn\":600}}\n",
            svc.url
        ),
    )
    .await;
    assert_eq!(
        late,
        "{\"error\":\"login cancelled by sign-out or account deletion\"}\n"
    );
    node.core.stop(goat2_pen_node::StopReason::Signal);
    let _ = node.task.await;
}

/// (c) An account deletion of a signed-in node the service lists: each step's result, the remote account gone, the
/// local state cleared and a gated node's relay hold kept until the next sign-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_reports_each_step_against_the_login_service() {
    let svc = p2g_support::LoginTest::start(&p2g_support::build_logintest(), Some(APPROVE));
    let home = scratch(&[]);
    let lane = AccountLane::new(AccountOptions::default());
    let node = start(&home, home.options(), &[&lane]).await;
    let sock = home.sock();
    let mesh = node.core.view().mesh_id.clone();
    // The service lists this node under the account (its own device flow and register, through the login client).
    let c = Client::new(&svc.url);
    let ctx = Ctx::background().with_timeout(TIMEOUT);
    let s = c.start(&ctx, Some(&home.id), "node-a").await.unwrap();
    let tok = c.wait(&ctx, &home.id, &s).await.unwrap();
    c.register_with_result(&ctx, &home.id, tok.assertion.as_ref().unwrap(), &mesh)
        .await
        .unwrap();
    lane.node()
        .unwrap()
        .set_local_account_state_now(Some(LocalAccountState {
            account_id: SUB.into(),
            login_url: svc.url.clone(),
            provider: "google".into(),
            entitlement_raw: Zeroizing::new(
                jwt(r#"{"exp":4102444800,"relayAllowed":true}"#).into_bytes(),
            ),
            ..LocalAccountState::default()
        }));

    let out = json(
        &ask(
            &sock,
            "{\"op\":\"account.delete\",\"confirm\":true,\"confirmPhrase\":\"DELETE ACCOUNT\"}\n"
                .into(),
        )
        .await,
    );
    let steps: Vec<(String, String)> = out["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["step"].as_str().unwrap().to_owned(),
                s["status"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let want: Vec<(String, String)> = [
        ("freeze_admissions", "ok"),
        ("delete_remote_account", "ok"),
        ("revoke_devices_and_push", "skipped"),
        ("unbind_mesh_account", "skipped"),
        ("clear_local_state", "ok"),
        ("disconnect_account_uplinks", "ok"),
    ]
    .iter()
    .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
    .collect();
    assert_eq!(steps, want, "{out}");
    assert_eq!(out["completed"], true, "{out}");
    assert_eq!(out["deleted"], true, "{out}");
    assert_eq!(out["accountId"], SUB);
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(out["steps"][1]["detail"], "deleted remotely");
    // The service no longer has the account.
    let again = c
        .delete_account(&ctx, Some(&home.id), SUB, std::time::SystemTime::now())
        .await
        .unwrap_err();
    assert!(again.is(Sentinel::AccountNotFound), "{again}");
    for f in [
        "account_state.json",
        "entitlement.token",
        "delete_intent.json",
    ] {
        assert!(!home.path(f).exists(), "{f} is gone");
    }
    assert!(
        home.path("account-deleted.hold").exists(),
        "a gated node stays held until a sign-in"
    );
    let st = json(&ask(&sock, "{\"op\":\"account.status\"}\n".into()).await);
    assert_eq!(st["signedIn"], false);
    assert_eq!(st["deleting"], false);
    node.core.stop(goat2_pen_node::StopReason::Signal);
    let _ = node.task.await;
}

/// (d) `entitlement.set` then `account.status`: the token signs the node in and its claims are the early access shown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entitlement_set_then_status() {
    let home = scratch(&[]);
    let lane = AccountLane::new(AccountOptions::default());
    let node = start(&home, home.options(), &[&lane]).await;
    let sock = home.sock();
    let tok = jwt(r#"{"exp":4102444800,"relayAllowed":true,"tier":"early","maxHosts":3}"#);
    let set = json(
        &ask(
            &sock,
            format!("{{\"op\":\"entitlement.set\",\"token\":\"{tok}\"}}\n"),
        )
        .await,
    );
    let st = json(&ask(&sock, "{\"op\":\"account.status\"}\n".into()).await);
    assert_eq!(set, st, "entitlement.set answers the status after it");
    assert_eq!(st["signedIn"], true, "{st}");
    assert_eq!(st["bound"], false);
    // Go reports early access only for a node with an account id or a binding (account.go:1378-1379).
    assert!(st.get("earlyAccess").is_none(), "{st}");
    assert_eq!(
        std::fs::read_to_string(home.path("entitlement.token")).unwrap(),
        tok
    );
    assert!(!home.path("account-signed-out").exists());
    // An account state without an entitlement keeps the one held (no account id was held before): its claims are the
    // early access shown.
    lane.node()
        .unwrap()
        .set_local_account_state_now(Some(LocalAccountState {
            account_id: "acct-d".into(),
            login_url: "https://login.invalid".into(),
            ..LocalAccountState::default()
        }));
    let st = json(&ask(&sock, "{\"op\":\"account.status\"}\n".into()).await);
    assert_eq!(st["accountId"], "acct-d", "{st}");
    assert_eq!(st["earlyAccess"]["tier"], "early", "{st}");
    assert_eq!(st["earlyAccess"]["relayAllowed"], true);
    assert_eq!(st["earlyAccess"]["maxHosts"], 3);
    assert_eq!(
        std::fs::read_to_string(home.path("entitlement.token")).unwrap(),
        tok
    );
    node.core.stop(goat2_pen_node::StopReason::Signal);
    let _ = node.task.await;
}
