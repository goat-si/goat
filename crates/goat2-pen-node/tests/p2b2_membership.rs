//! P2-2b, membership and the account lane wired together (P2-G hand-offs 1, 8 and 9 and the account steps of P2-B's
//! operations), through the real control socket, on the fixtures of `p2b2_support.rs`.
//!
//! Covered: an invite join waits for an account admission under way, and the daemon's stop (the join op's context, as
//! in Go) ends that wait with "context canceled"; bound invites made, read, waited on and cancelled through the
//! membership port on P2-B's live invite book; the account fence of a join's and an adopt's mesh replacement (closing
//! the account-verified browsers too, review round 1 finding D); the push revocation of a revoked node and of a leaving
//! node; `lock on` and off on a daemon that honours account state.
#![cfg(unix)]

#[path = "p2b2_support.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_pen_node::membership::{ERR_CONTEXT_CANCELED, NO_DIALER};
use goat2_pen_node::runtime::StopReason;
use goat2_pen_proto::identity::PenIdentity;
use serde_json::json;
use support::common::*;
use support::*;

/// Hand-off 9 (`ops.go:208-220`, `outgoing.go:16-33`): an invite join started while an account admission is counted
/// waits for it (then goes on to the dial, which fails without P2-D here); a second one, waiting the same way, ends
/// with "context canceled" when its context (the daemon's run context, as Go's join op) ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invite_join_waits_for_account_admissions_and_its_cancel_ends_the_wait() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let n = node(Setup {
        account: true,
        ..Setup::default()
    })
    .await;
    let token = n.token().await;
    let acct = n.acct();
    let admissions = &acct.shared().admissions;
    admissions.fetch_add(1, Ordering::SeqCst);
    let first = join_in_background(&n, &token);
    until(|| n.mem().joining_out()).await;
    still_waiting(&first, "the join (an account admission is counted)").await;
    admissions.fetch_sub(1, Ordering::SeqCst);
    let r = tokio::time::timeout(WAIT, first).await.unwrap().unwrap();
    assert_eq!(r, json!({"error": NO_DIALER}));
    assert!(!n.mem().joining_out());

    admissions.fetch_add(1, Ordering::SeqCst);
    let second = join_in_background(&n, &token);
    until(|| n.mem().joining_out()).await;
    still_waiting(&second, "the join (an account admission is counted)").await;
    n.run.core.stop(StopReason::Signal);
    let r = tokio::time::timeout(WAIT, second).await.unwrap().unwrap();
    assert_eq!(r, json!({"error": ERR_CONTEXT_CANCELED}));
    assert!(
        !n.mem().joining_out(),
        "the joining-out flag outlived the cancel"
    );
    let stopped = tokio::time::timeout(WAIT, n.run.task)
        .await
        .expect("the daemon did not stop")
        .expect("the daemon task failed");
    assert_eq!(stopped, Ok(StopReason::Signal));
}

/// Hand-off 1: with the membership port connected the bound lines are served on P2-B's live invite book: the invite is
/// in that book and in offers.json, its status reads it, and a cancel ends its wait through the book's end hook.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_invite_runs_on_the_live_book_through_the_membership_port() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let n = node(Setup {
        account: true,
        ..Setup::default()
    })
    .await;
    let status = n.ask(json!({"op": "status"})).await;
    assert!(
        status["features"].to_string().contains("invite.subject/1"),
        "{status}"
    );
    let j = PenIdentity::generate().unwrap();
    let sub = json!({"signPub": j.sign_pub_b64(), "noisePub": j.noise_pub_b64(), "name": "j"});
    let mut w = Client::verified(&n.s.sock()).await;
    let soon = n.run.core.now_ms() + 600_000;
    let line =
        json!({"op": "invite", "wait": true, "mintId": "m1", "expiresAt": soon, "subject": sub});
    w.send(
        format!(
            "{line}
"
        )
        .as_bytes(),
    )
    .await;
    let first = w.json().await;
    assert_eq!(first["mintId"], "m1", "{first}");
    let id = first["id"].as_str().unwrap().to_owned();
    assert_eq!(n.mem().book().state_of(&id, n.run.core.now_ms()), "live");
    let on_disk = std::fs::read_to_string(n.s.path("offers.json")).unwrap();
    assert!(on_disk.contains(&id), "{on_disk}");
    let st = n.ask(json!({"op": "invite.status", "mintId": "m1"})).await;
    assert_eq!(st["state"], "live", "{st}");
    let c = n.ask(json!({"op": "invite.cancel", "mintId": "m1"})).await;
    assert_eq!(
        c,
        json!({"t": "invite-cancel", "mintId": "m1", "state": "cancelled"})
    );
    assert_eq!(w.json().await, json!({"t": "cancelled"}));
    assert_eq!(
        n.mem().book().state_of(&id, n.run.core.now_ms()),
        "cancelled"
    );
    let st = n.ask(json!({"op": "invite.status", "inviteId": id})).await;
    assert_eq!(st["state"], "cancelled", "{st}");
}

/// `replaceMesh`'s account fence (`ops.go:313-332`): a join that replaced the mesh bumped the account generation once,
/// cleared the phone admissions and the room key, revoked the temporary web sessions and closed the account-verified
/// browsers (review finding D: those were admitted for the old mesh); an adopt's replacement does all of it again.
/// Fails without the `close_account_verified_clients` call in `Account::replace_mesh_fenced` (the fourth count stays 0).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_join_replacement_runs_the_account_fence() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let net = Arc::new(Net::default());
    let inviter = node(Setup {
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    let clients = Arc::new(Clients::default());
    let joiner = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        clients: Some(Arc::clone(&clients)),
        ..Setup::default()
    })
    .await;
    let gen0 = joiner.acct().shared().acct_gen.load(Ordering::SeqCst);
    let token = inviter.token().await;
    let ls = joiner.ask(json!({"op": "join", "token": token})).await;
    assert_eq!(ls["members"].as_array().map(Vec::len), Some(2), "{ls}");
    assert_eq!(joiner.acct_gen(), gen0 + 1);
    assert_eq!(clients.counts(), (1, 1, 1, 1));

    // the joined set again, as goat2-pen login leaves it: adopting it replaces the mesh through the same fence
    std::fs::copy(joiner.s.path("mesh.json"), joiner.s.path("joined.json")).unwrap();
    let ls = joiner.ask(json!({"op": "adopt"})).await;
    assert_eq!(ls["members"].as_array().map(Vec::len), Some(2), "{ls}");
    assert!(
        joiner.file("joined.json").is_none(),
        "adopt keeps joined.json"
    );
    assert_eq!(joiner.acct_gen(), gen0 + 2);
    assert_eq!(clients.counts(), (2, 2, 2, 2));
}

/// `revoke` (`ops.go:60-63`) revokes the push devices of the revoked node; `leave` (`ops.go:126-137`) those of
/// the leaving node, before its keys go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoke_and_leave_revoke_the_push_devices_of_the_node_that_goes() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let net = Arc::new(Net::default());
    let (a_log, b_log) = (Revoked::default(), Revoked::default());
    let a = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        revoked: Some(Arc::clone(&a_log)),
        ..Setup::default()
    })
    .await;
    let b = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        revoked: Some(Arc::clone(&b_log)),
        ..Setup::default()
    })
    .await;
    let c = node(Setup {
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    for j in [&b, &c] {
        let token = a.token().await;
        let ls = j.ask(json!({"op": "join", "token": token})).await;
        assert!(ls["members"].as_array().is_some(), "{ls}");
    }
    let c_key = c.run.core.keys().sign_pub.clone();
    let r = a.ask(json!({"op": "revoke", "subject": c_key})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        *a_log.lock().unwrap(),
        vec![vec![c.run.core.keys().node_id.clone()]]
    );
    let r = b.ask(json!({"op": "leave"})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        *b_log.lock().unwrap(),
        vec![vec![b.run.core.keys().node_id.clone()]]
    );
    assert!(!b.s.path("identity.json").exists());
}

/// `setLock` (`account.go:375-400`) on a daemon that honours account state: on signs a lock, on again while explicitly
/// locked signs nothing, off unlocks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lock_on_and_off_with_account_state_honoured() {
    let n = node(Setup {
        honour: true,
        ..Setup::default()
    })
    .await;
    let on = n.ask(json!({"op": "lock", "on": true})).await;
    assert_eq!(on["locked"], true, "{on}");
    assert!(n.run.core.view().locked && n.run.core.view().explicit_lock);
    let signed = std::fs::read(n.s.path("mesh.json")).unwrap();
    let again = n.ask(json!({"op": "lock", "on": true})).await;
    assert_eq!(again["locked"], true, "{again}");
    assert_eq!(
        std::fs::read(n.s.path("mesh.json")).unwrap(),
        signed,
        "a second lock on signed a record"
    );
    let off = n.ask(json!({"op": "lock", "on": false})).await;
    assert_eq!(off["locked"], false, "{off}");
    assert!(!n.run.core.view().locked);
}
