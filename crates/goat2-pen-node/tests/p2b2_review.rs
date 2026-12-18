//! P2-2b review round 1, finding A: no account-deletion check guarded a plain invite, a served join, a join or an
//! adopt. While an account deletion runs (Go's `isAccountDeleting`, `pen/internal/daemon/account.go:100-102`) each
//! is refused with Go's answer (`control.go:733-735`, `accept.go:311-314`, `ops.go:191-193`, `:239-241`) and
//! changes nothing on disk (offers.json, mesh.json and joined.json as they were, no invite burned, no account fence),
//! also when the deletion begins during one of their waits (the account admissions, the join session, the admission
//! lock). Nodes run in this process on the fixtures of `p2b2_support.rs`; the deletion is marked running through the
//! account lane's shared state, as `beginAccountDeletion` marks it (`account.go:1015-1025`).
#![cfg(unix)]

#[path = "p2b2_support.rs"]
mod support;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use goat2_pen_node::membership::ACCOUNT_DELETING;
use serde_json::json;
use support::common::*;
use support::*;

/// Review finding A (`control.go:733-735`, `ops.go:191-193`, `:239-241`): while an account deletion runs, a plain
/// invite (with or without `wait`), a join and an adopt answer "account deletion is in progress" and write nothing:
/// offers.json, mesh.json and joined.json stay as they were on both nodes (the inviter's invite stays unused) and the
/// account fence never runs. Once the deletion ended the same adopt and join go through. Fails without the guards in
/// `create_invite`, `join` and `adopt` (the invite is made, the join and the adopt replace the mesh).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_deletion_refuses_plain_invites_joins_and_adopts() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let net = Arc::new(Net::default());
    let inviter = node(Setup {
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    let clients = Arc::new(Clients::default());
    let n = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        clients: Some(Arc::clone(&clients)),
        ..Setup::default()
    })
    .await;
    let token = inviter.token().await;
    std::fs::copy(n.s.path("mesh.json"), n.s.path("joined.json")).unwrap();
    let (mine, theirs, gen0) = (files(&n), files(&inviter), n.acct_gen());

    n.deleting(true);
    let refused = json!({"error": ACCOUNT_DELETING});
    let invite = json!({"op": "invite", "ttlMs": 60000});
    assert_eq!(n.ask(invite).await, refused);
    let invite = json!({"op": "invite", "ttlMs": 60000, "wait": true});
    assert_eq!(n.ask(invite).await, refused);
    let join = json!({"op": "join", "token": token});
    assert_eq!(n.ask(join.clone()).await, refused);
    // checked first, as Go checks it (`ops.go:191-193`): before the token is read
    assert_eq!(n.ask(json!({"op": "join", "token": "x"})).await, refused);
    assert_eq!(n.ask(json!({"op": "adopt"})).await, refused);
    assert_eq!(files(&n), mine, "the deletion saw this node's files change");
    assert_eq!(files(&inviter), theirs, "the inviter's invite was used");
    assert!(!n.mem().book().any_live(n.run.core.now_ms()));
    assert_eq!((n.acct_gen(), clients.counts()), (gen0, (0, 0, 0, 0)));

    n.deleting(false);
    let ls = n.ask(json!({"op": "adopt"})).await;
    assert!(ls["members"].is_array(), "{ls}");
    let ls = n.ask(join).await;
    assert_eq!(ls["members"].as_array().map(Vec::len), Some(2), "{ls}");
    assert_eq!(n.acct_gen(), gen0 + 2);
}

/// Review finding A (`accept.go:311-314`): an inviter whose account deletion runs serves no join: the session is closed
/// 4401 before the offer (the joiner reads none), the invite stays unused in offers.json and neither mesh changes.
/// Once the deletion ended the same invite admits the joiner. Fails without the deletion check of
/// `Membership::serve_join` before the offer (an offer is sent; the commit's check alone then refuses the card).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_inviter_deleting_its_account_serves_no_join() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let net = Arc::new(Net::default());
    let inviter = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    let joiner = node(Setup {
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    let join = json!({"op": "join", "token": inviter.token().await});
    let (theirs, mine) = (files(&inviter), files(&joiner));
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = Arc::clone(&seen);
    *net.tap.lock().unwrap() = Some(Arc::new(move |t: &str| {
        log.lock().unwrap().push(t.to_owned());
        Box::pin(async {})
    }));
    inviter.deleting(true);
    assert_eq!(
        joiner.ask(join.clone()).await,
        json!({"error": REFUSED_4401})
    );
    *net.tap.lock().unwrap() = None;
    assert_eq!(
        *seen.lock().unwrap(),
        Vec::<String>::new(),
        "an offer was sent"
    );
    assert_eq!((files(&inviter), files(&joiner)), (theirs, mine));
    inviter.deleting(false);
    let ls = joiner.ask(join).await;
    assert_eq!(ls["members"].as_array().map(Vec::len), Some(2), "{ls}");
}

/// Review finding A, a deletion that begins while a join is served (after the admission lock was taken, while the
/// joiner's card is on its way): the commit that would burn the invite refuses it, so the invite stays unused and the
/// inviter's mesh admits nobody. Fails without the deletion check in `serve_join_locked`'s commit (the join succeeds).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deletion_begun_while_a_join_is_served_burns_nothing() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let net = Arc::new(Net::default());
    let inviter = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    let joiner = node(Setup {
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    let join = json!({"op": "join", "token": inviter.token().await});
    let (theirs, mine) = (files(&inviter), files(&joiner));
    let acct = inviter.acct();
    *net.tap.lock().unwrap() = Some(tap_on("card", move || {
        acct.shared().deleting.store(true, Ordering::SeqCst);
    }));
    assert_eq!(
        joiner.ask(join.clone()).await,
        json!({"error": REFUSED_4401})
    );
    assert!(inviter.mem().account_deleting(), "the card was never sent");
    assert_eq!((files(&inviter), files(&joiner)), (theirs, mine));
    *net.tap.lock().unwrap() = None;
    inviter.deleting(false);
    let ls = joiner.ask(join).await;
    assert_eq!(ls["members"].as_array().map(Vec::len), Some(2), "{ls}");
}

/// Review finding A, a deletion on the joiner that begins while its join session runs (once the inviter's records are
/// in): the join, rechecking after the wait for the admission lock, answers "account deletion is in progress" and
/// replaces nothing (mesh.json as it was, no account fence). Fails without that recheck in `Membership::join`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deletion_begun_while_a_join_runs_replaces_nothing() {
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
    let join = json!({"op": "join", "token": inviter.token().await});
    let (mine, gen0) = (files(&joiner), joiner.acct_gen());
    let acct = joiner.acct();
    *net.tap.lock().unwrap() = Some(tap_on("done", move || {
        acct.shared().deleting.store(true, Ordering::SeqCst);
    }));
    assert_eq!(joiner.ask(join).await, json!({"error": ACCOUNT_DELETING}));
    *net.tap.lock().unwrap() = None;
    assert_eq!(files(&joiner), mine);
    assert_eq!(joiner.run.core.view().members.len(), 1);
    assert_eq!((joiner.acct_gen(), clients.counts()), (gen0, (0, 0, 0, 0)));
    assert!(!joiner.mem().joining_out());
}

/// Review finding A, a deletion that begins while a join waits for an account admission (`ops.go:208-220`): the join
/// rechecks once the wait ended and answers "account deletion is in progress". Fails without the recheck after
/// `begin_outgoing_join` (the join goes on to the dial and answers `NO_DIALER`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deletion_begun_while_a_join_waits_for_admissions_ends_it() {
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
    let join = join_in_background(&n, &token);
    until(|| n.mem().joining_out()).await;
    n.deleting(true);
    admissions.fetch_sub(1, Ordering::SeqCst);
    let r = tokio::time::timeout(WAIT, join).await.unwrap().unwrap();
    assert_eq!(r, json!({"error": ACCOUNT_DELETING}));
    assert!(!n.mem().joining_out());
    // adopt checks first too (`ops.go:239-241`): before it looks for joined.json, which this node has none of
    assert_eq!(
        n.ask(json!({"op": "adopt"})).await,
        json!({"error": ACCOUNT_DELETING})
    );
}

/// Review finding A, a deletion that begins while an adopt waits for the admission lock (a served join holds it): the
/// adopt, rechecking under the lock, answers "account deletion is in progress" and replaces nothing (joined.json and
/// mesh.json as they were, no account fence); the served join, its commit refused, burns nothing. Fails without the
/// deletion check in `adopt`'s check under the lock (the adopt replaces the mesh).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deletion_begun_while_an_adopt_waits_for_the_admission_lock_replaces_nothing() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let net = Arc::new(Net::default());
    let clients = Arc::new(Clients::default());
    let n = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        clients: Some(Arc::clone(&clients)),
        ..Setup::default()
    })
    .await;
    let joiner = node(Setup {
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    let token = n.token().await;
    std::fs::copy(n.s.path("mesh.json"), n.s.path("joined.json")).unwrap();
    let (mine, gen0) = (files(&n), n.acct_gen());
    // the joiner's card waits for `release`, while n serves the join under its admission lock
    let (reached_tx, reached) = tokio::sync::oneshot::channel::<()>();
    let reached_tx = Mutex::new(Some(reached_tx));
    let release = Arc::new(tokio::sync::Notify::new());
    let hold = Arc::clone(&release);
    *net.tap.lock().unwrap() = Some(Arc::new(move |t: &str| {
        if t != "card" {
            return Box::pin(async {});
        }
        if let Some(tx) = reached_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let hold = Arc::clone(&hold);
        Box::pin(async move { hold.notified().await })
    }));
    let joining = join_in_background(&joiner, &token);
    tokio::time::timeout(WAIT, reached).await.unwrap().unwrap();
    let adopt = ask_in_background(&n, json!({"op": "adopt"}));
    still_waiting(&adopt, "the adopt (a served join holds the admission lock)").await;
    n.deleting(true);
    release.notify_one();
    let r = tokio::time::timeout(WAIT, adopt).await.unwrap().unwrap();
    assert_eq!(r, json!({"error": ACCOUNT_DELETING}));
    let r = tokio::time::timeout(WAIT, joining).await.unwrap().unwrap();
    assert_eq!(r, json!({"error": REFUSED_4401}));
    *net.tap.lock().unwrap() = None;
    assert_eq!(files(&n), mine);
    assert_eq!(n.run.core.view().members.len(), 1);
    assert_eq!((n.acct_gen(), clients.counts()), (gen0, (0, 0, 0, 0)));
}
