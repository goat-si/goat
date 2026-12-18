//! P2-2b review round 2 (C4): the residual races between an account deletion and the work it must stop.
//!
//! P1-a, replacement against deletion: a join checked the deletion only before its waits (`ops.go:191`, `:208-220`;
//! Go's `replaceMesh` reads no deletion state, `ops.go:279-352`), so a join outstanding while a whole deletion ran
//! (`account.go:1967-1973` marks it and samples the view) replaced the mesh after the deletion sampled it. Now the
//! deletion is marked under `acctSave` with its count raised, and every replacement's fence refuses, under the same
//! lock, one that a deletion overtook since it started.
//!
//! P1-b, invite against the deletion's sweep: a plain invite (`control.go:733-760`) and a bound mint
//! (`boundinvite.go:140-143`) checked the deletion before choosing their relays and before the book's lock, so one held
//! there across the deletion's `CancelAllLive` (`account.go:2088`) was published into the swept book. Now the sweep
//! raises the book's epoch and the publication is refused when it moved. Relay selection is held by a [`RelayHooks`]
//! whose `mesh_relays` waits for the test.
//!
//! Each deletion here is a real `account.delete` (the six-step cascade) on a node without an account, run to its end;
//! each test names, in its doc comment, what it fails on without the fix.
#![cfg(unix)]

#[path = "p2b2_support.rs"]
mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use goat2_pen_node::Core;
use goat2_pen_node::membership::{ACCOUNT_DELETING, RelayHooks};
use goat2_pen_proto::identity::PenIdentity;
use serde_json::{Value, json};
use support::common::*;
use support::*;

/// The account deletion, confirmed, run to its end on `n`: its answer.
async fn delete_account(n: &Node) -> Value {
    let r = n
        .ask(json!({"op": "account.delete", "confirm": true, "confirmPhrase": "DELETE ACCOUNT"}))
        .await;
    assert!(r["steps"].is_array(), "the deletion did not run: {r}");
    assert!(!n.acct().is_account_deleting(), "the deletion did not end");
    r
}

/// Relay selection that, once armed, signals `entered` and blocks the op (off its runtime worker) until `release` (bounded by
/// [`WAIT`]; a missing release fails the test), then answers config.json's relays.
struct HeldRelays {
    armed: AtomicBool,
    entered: Mutex<mpsc::Sender<()>>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl RelayHooks for HeldRelays {
    fn mesh_relays(&self, core: &Core) -> Vec<String> {
        if self.armed.swap(false, Ordering::SeqCst) {
            let _ = self.entered.lock().unwrap().send(());
            // off the runtime worker, so the tasks queued on it (the deletion's among them) go on meanwhile
            let released =
                tokio::task::block_in_place(|| self.release.lock().unwrap().recv_timeout(WAIT));
            assert!(released.is_ok(), "the test never released relay selection");
        }
        core.config().relay_list()
    }
}

/// A node with the account lane whose relay selection the test can hold: the node, the hook, what signals the hold and
/// what releases it.
async fn held_node() -> (Node, Arc<HeldRelays>, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (entered_tx, entered) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let held = Arc::new(HeldRelays {
        armed: AtomicBool::new(false),
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
    });
    let n = node(Setup {
        account: true,
        relays: Some(Arc::clone(&held) as Arc<dyn RelayHooks>),
        ..Setup::default()
    })
    .await;
    (n, held, entered, release)
}

/// Waits (bounded) until the held op reached relay selection.
async fn reached(entered: mpsc::Receiver<()>) {
    tokio::task::spawn_blocking(move || entered.recv_timeout(WAIT))
        .await
        .unwrap()
        .expect("the op reached relay selection");
}

/// P1-a: a token join outstanding (its inviter's records in, the replacement still to come) while a whole account
/// deletion runs and ends on the joiner answers "account deletion is in progress" and replaces nothing: mesh.json and
/// offers.json as the deletion left them, the joiner alone in its pre-join mesh, no account fence. Fails without the
/// deletion count checked in the replacement's fence (`Account::replace_mesh_fenced`): the deletion has ended, so the
/// join's own rechecks pass and it replaces the mesh the deletion sampled.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_deletion_that_ends_while_a_token_join_is_outstanding_leaves_the_pre_join_mesh() {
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
    let token = inviter.token().await;
    let start = joiner.run.core.view().mesh_id.clone();
    // the joiner's join waits once the inviter's `done` is in, until `release`
    let (reached_tx, reached_done) = tokio::sync::oneshot::channel::<()>();
    let reached_tx = Mutex::new(Some(reached_tx));
    let release = Arc::new(tokio::sync::Notify::new());
    let hold = Arc::clone(&release);
    *net.tap.lock().unwrap() = Some(Arc::new(move |t: &str| {
        if t != "done" {
            return Box::pin(async {});
        }
        if let Some(tx) = reached_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let hold = Arc::clone(&hold);
        Box::pin(async move { hold.notified().await })
    }));
    let joining = join_in_background(&joiner, &token);
    tokio::time::timeout(WAIT, reached_done)
        .await
        .unwrap()
        .unwrap();
    delete_account(&joiner).await;
    let (mine, gen0, asked) = (files(&joiner), joiner.acct_gen(), clients.counts());
    release.notify_one();
    let r = tokio::time::timeout(WAIT, joining).await.unwrap().unwrap();
    *net.tap.lock().unwrap() = None;
    assert_eq!(r, json!({"error": ACCOUNT_DELETING}));
    assert_eq!(files(&joiner), mine, "the join changed the joiner's files");
    let v = joiner.run.core.view();
    assert_eq!((v.mesh_id.as_str(), v.members.len()), (start.as_str(), 1));
    assert_eq!((joiner.acct_gen(), clients.counts()), (gen0, asked));
    assert!(!joiner.mem().joining_out());
}

/// Review round 3: a deletion that completes while a token join waits for the inviter's offer ends the join before
/// its card goes out (the card is what lets the inviter sign the admit, `mesh/join.go:215-219`): the join answers
/// "account deletion is in progress", the inviter's mesh does not gain the joiner and its invite is not burned.
/// Fails without the deletion check at the card (the inviter admits a node that then refuses the replacement).
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_deletion_before_the_card_sends_no_card() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let net = Arc::new(Net::default());
    let inviter = node(Setup {
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    let joiner = node(Setup {
        account: true,
        net: Some(Arc::clone(&net)),
        ..Setup::default()
    })
    .await;
    let token = inviter.token().await;
    let start = joiner.run.core.view().mesh_id.clone();
    // the joiner's join waits once the inviter's offer is in, until `release`
    let (reached_tx, reached_offer) = tokio::sync::oneshot::channel::<()>();
    let reached_tx = Mutex::new(Some(reached_tx));
    let release = Arc::new(tokio::sync::Notify::new());
    let hold = Arc::clone(&release);
    *net.tap.lock().unwrap() = Some(Arc::new(move |t: &str| {
        if t != "offer" {
            return Box::pin(async {});
        }
        if let Some(tx) = reached_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let hold = Arc::clone(&hold);
        Box::pin(async move { hold.notified().await })
    }));
    let joining = join_in_background(&joiner, &token);
    tokio::time::timeout(WAIT, reached_offer)
        .await
        .unwrap()
        .unwrap();
    delete_account(&joiner).await;
    release.notify_one();
    let r = tokio::time::timeout(WAIT, joining).await.unwrap().unwrap();
    *net.tap.lock().unwrap() = None;
    assert_eq!(r, json!({"error": ACCOUNT_DELETING}));
    let v = joiner.run.core.view();
    assert_eq!((v.mesh_id.as_str(), v.members.len()), (start.as_str(), 1));
    let vi = inviter.run.core.view();
    assert_eq!(vi.members.len(), 1, "the inviter admitted the joiner");
    assert!(
        inviter.mem().book().any_live(inviter.run.core.now_ms()),
        "the invite was burned"
    );
}

/// P1-b: a plain invite whose maker passed the deletion check and was held in relay selection while a whole account
/// deletion (its `CancelAllLive` sweep included) ran is refused with "account deletion is in progress" when it would
/// be published: offers.json gets no entry and no invite is live. Once the deletion ended, a new invite is made. Fails
/// without the sweep epoch (the invite is published into the swept book).
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_plain_invite_held_across_the_deletion_sweep_is_refused() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let (n, held, entered, release) = held_node().await;
    let before = n.file("offers.json");
    held.armed.store(true, Ordering::SeqCst);
    let invite = ask_in_background(&n, json!({"op": "invite", "ttlMs": 60000}));
    reached(entered).await;
    delete_account(&n).await;
    release.send(()).unwrap();
    let r = tokio::time::timeout(WAIT, invite).await.unwrap().unwrap();
    assert_eq!(r, json!({"error": ACCOUNT_DELETING}));
    assert_eq!(
        n.file("offers.json"),
        before,
        "the refused invite was written"
    );
    assert!(!n.mem().book().any_live(n.run.core.now_ms()));
    // not sticky: an invite decided after the deletion is made
    let r = n.ask(json!({"op": "invite", "ttlMs": 60000})).await;
    assert!(r["token"].is_string(), "{r}");
}

/// P1-b, the bound mint: a bound invite (`subject`, `mintId`, `expiresAt`) held in relay selection across a whole
/// account deletion
/// is refused with "account deletion is in progress" when it would be published: offers.json gets no entry, no invite
/// is live, and the mint id stays free (a later mint with it succeeds). Fails without the sweep epoch checked in
/// `create_bound` (the bound invite is published into the swept book).
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_bound_mint_held_across_the_deletion_sweep_is_refused() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let (n, held, entered, release) = held_node().await;
    let j = PenIdentity::generate().unwrap();
    let at = n.run.core.now_ms() + 600_000;
    let bound = json!({"op": "invite", "mintId": "mint-1", "expiresAt": at, "subject": {
        "signPub": j.sign_pub_b64(), "noisePub": j.noise_pub_b64(), "name": "j"
    }});
    let before = n.file("offers.json");
    held.armed.store(true, Ordering::SeqCst);
    let mint = ask_in_background(&n, bound.clone());
    reached(entered).await;
    delete_account(&n).await;
    release.send(()).unwrap();
    let r = tokio::time::timeout(WAIT, mint).await.unwrap().unwrap();
    assert_eq!(r, json!({"error": ACCOUNT_DELETING}));
    assert_eq!(
        n.file("offers.json"),
        before,
        "the refused mint was written"
    );
    assert!(!n.mem().book().any_live(n.run.core.now_ms()));
    let r = n.ask(bound).await;
    assert_eq!(r["mintId"], "mint-1", "{r}");
}
