//! Part `local` on a real daemon core (scratch home, no network, no control socket): the account files, every
//! sign-in path, status shapes, the ops, logout with push revocation, the sign-out request and the deletion hold. The
//! state is put in place through the part's own functions after `Daemon::new`, so D7a stays as it is.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_pen_proto::control::Request;
use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::mesh::record;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::account_state::SIGNOUT_PENDING_FILE;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;
use zeroize::Zeroizing;

use super::super::client::{AccountIdentity, Ctx};
use super::super::{Account, AccountLane, AccountOptions};
use super::*;
use crate::runtime::{Daemon, Options as DaemonOptions};

pub(super) struct Node {
    _dir: tempfile::TempDir,
    home: Home,
    pub(super) acct: Arc<Account>,
    lane: AccountLane,
    logs: Arc<Mutex<Vec<String>>>,
    _d: Daemon,
}

pub(super) fn node(f: impl FnOnce(&mut DaemonOptions, &mut AccountOptions)) -> Node {
    let mut b = tempfile::Builder::new();
    b.prefix("p2g-local-");
    // /tmp on Unix keeps any socket path under a home short; the system's temporary folder elsewhere
    let dir = if cfg!(unix) {
        b.tempdir_in("/tmp")
    } else {
        b.tempdir()
    }
    .unwrap();
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let (id, _) = home.ensure_identity().unwrap();
    home.save_config(&Config {
        name: "node-a".into(),
        ..Config::default()
    })
    .unwrap();
    MeshFile::found(
        &home,
        record::EPOCH_SHARED,
        &id,
        "node-a",
        1_700_000_000_000,
    )
    .unwrap();
    let logs = Arc::new(Mutex::new(Vec::new()));
    let l = Arc::clone(&logs);
    let mut o = DaemonOptions::new(home.clone());
    o.log = Arc::new(move |m: &str| l.lock().unwrap().push(m.to_owned()));
    let mut ao = AccountOptions::default();
    f(&mut o, &mut ao);
    let mut d = Daemon::new(o).unwrap();
    let lane = AccountLane::new(ao);
    d.install(&lane).unwrap();
    let acct = lane.node().unwrap();
    Node {
        _dir: dir,
        home,
        acct,
        lane,
        logs,
        _d: d,
    }
}

fn jwt(claims: &str) -> String {
    format!(
        "eyJhbGciOiJFZERTQSJ9.{}.sig",
        URL_SAFE_NO_PAD.encode(claims)
    )
}

pub(super) fn signed_in_state(ent: &str) -> LocalAccountState {
    LocalAccountState {
        account_id: "acct_1".into(),
        login_url: "https://auth.example".into(),
        provider: "google".into(),
        identities: vec![AccountIdentity {
            provider: "google".into(),
            provider_sub: "g-1".into(),
            email: "a@example.com".into(),
            ..AccountIdentity::default()
        }],
        push_device_ids: vec!["dev-1".into()],
        entitlement_raw: Zeroizing::new(ent.as_bytes().to_vec()),
        mesh_vouched: false,
    }
}

/// The file is the owner's only (0600) where Unix modes exist; elsewhere only that it exists.
fn assert_private(home: &Home, name: &str) {
    let md = std::fs::metadata(home.path(name)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(md.permissions().mode() & 0o777, 0o600, "{name}");
    }
    #[cfg(not(unix))]
    assert!(md.is_file(), "{name}");
}

fn req(line: &str) -> Request {
    Request::decode(line.as_bytes()).unwrap()
}

#[tokio::test]
async fn a_sign_in_writes_go_files_and_status_answers_in_go_shape() {
    let n = node(|_, _| {});
    let a = &n.acct;
    assert!(!a.signed_in());
    let pokes = n.lane_pokes();
    let ent = jwt(r#"{"tier":"pro","relayAllowed":true}"#);
    a.set_local_account_state(None, Some(signed_in_state(&format!(" {ent}\n"))))
        .unwrap();
    assert!(a.signed_in());
    assert_eq!(a.entitlement_token(), ent);
    assert_eq!(
        std::fs::read_to_string(n.home.path(ACCOUNT_STATE_FILE)).unwrap(),
        "{\n  \"accountId\": \"acct_1\",\n  \"loginUrl\": \"https://auth.example\",\n  \"provider\": \"google\",\n  \"account_identities\": [\n    {\n      \"provider\": \"google\",\n      \"providerSub\": \"g-1\",\n      \"email\": \"a@example.com\"\n    }\n  ],\n  \"pushDeviceIds\": [\n    \"dev-1\"\n  ]\n}\n"
    );
    assert_eq!(
        std::fs::read_to_string(n.home.path(ENTITLEMENT_TOKEN_FILE)).unwrap(),
        ent
    );
    assert_private(&n.home, ACCOUNT_STATE_FILE);
    assert_private(&n.home, ENTITLEMENT_TOKEN_FILE);
    assert!(n.lane_pokes() > pokes, "a sign-in pokes the refresh");
    a.cache_entitlement_counts("acct_1", Some(2), None);
    a.cache_entitlement_counts("other", Some(9), Some(9));
    let st = a.account_status();
    let mesh = a.core.view().mesh_id.clone();
    let want = format!(
        "{{\"bound\":false,\"signedIn\":true,\"meshId\":\"{mesh}\",\"acctGen\":{},\"accountId\":\"acct_1\",\"loginUrl\":\"https://auth.example\",\"provider\":\"google\",\"deleting\":false,\"account_identities\":[{{\"provider\":\"google\",\"providerSub\":\"g-1\",\"email\":\"a@example.com\"}}],\"pushDeviceIds\":[\"dev-1\"],\"uplink\":\"{}\",\"earlyAccess\":{{\"status\":\"earlyAccess\",\"relayAllowed\":true,\"tier\":\"pro\",\"hostsUsed\":2,\"maxHosts\":15,\"maxPhones\":5,\"allowProxy\":false,\"monthlyCapBytes\":1073741824000}}}}\n",
        st.acct_gen, st.uplink
    );
    assert_eq!(String::from_utf8(encoder_line(&st)).unwrap(), want);
    assert!(
        !String::from_utf8(encoder_line(&st))
            .unwrap()
            .contains("eyJ")
    );
    // A signed-out marker hides the counts and the sign-in.
    a.set_signed_out_marker(true);
    let st = a.account_status();
    assert!(!st.signed_in);
    assert_eq!(st.early_access.unwrap().hosts_used, None);
}

impl Node {
    fn lane_pokes(&self) -> u64 {
        self.acct.local.cell.pokes()
    }
}

#[tokio::test]
async fn a_new_state_keeps_the_same_accounts_entitlement_and_push_devices_only() {
    let n = node(|_, _| {});
    let a = &n.acct;
    a.set_local_account_state_now(Some(signed_in_state("tok-1")));
    a.cache_entitlement_counts("acct_1", Some(1), Some(1));
    // The same account, without entitlement or push devices: both kept, counts kept.
    let mut same = signed_in_state("");
    same.push_device_ids.clear();
    a.set_local_account_state_now(Some(same));
    assert_eq!(a.entitlement_token(), "tok-1");
    assert_eq!(a.account_status().push_devices, vec!["dev-1"]);
    assert_eq!(a.local.cell.with(|i| i.active_hosts), Some(1));
    // Another account: nothing carried over, counts dropped, the token file removed.
    let mut other = signed_in_state("");
    other.account_id = "acct_2".into();
    other.push_device_ids.clear();
    a.set_local_account_state_now(Some(other));
    assert_eq!(a.entitlement_token(), "");
    assert!(a.account_status().push_devices.is_empty());
    assert_eq!(a.local.cell.with(|i| i.active_hosts), None);
    assert!(!n.home.path(ENTITLEMENT_TOKEN_FILE).exists());
    // None clears everything.
    a.set_local_account_state_now(None);
    assert!(!a.signed_in());
    assert!(!n.home.path(ACCOUNT_STATE_FILE).exists());
}

#[tokio::test]
async fn refused_sign_ins_change_nothing() {
    let n = node(|_, _| {});
    let a = &n.acct;
    let (ctx, cancel) = Ctx::background().with_cancel();
    cancel.cancel();
    let e = a
        .set_local_account_state(Some(&ctx), Some(signed_in_state("t")))
        .unwrap_err();
    assert_eq!(e.to_string(), ERR_LOGIN_FLIGHT_FORGOTTEN);
    let guard = || Err::<(), _>("no".to_owned());
    let e = a
        .set_local_account_state_guarded(None, Some(signed_in_state("t")), Some(&guard))
        .unwrap_err();
    assert_eq!(e, SetStateError::Guard("no".into()));
    a.shared.deleting.store(true, Ordering::SeqCst);
    let e = a
        .set_local_account_state(None, Some(signed_in_state("t")))
        .unwrap_err();
    assert_eq!(e.to_string(), "this account is currently being deleted");
    assert!(!a.signed_in());
    assert!(!n.home.path(ACCOUNT_STATE_FILE).exists());
}

#[tokio::test]
async fn entitlement_set_trims_persists_clears_the_marker_and_ends_a_request() {
    let n = node(|_, _| {});
    let a = &n.acct;
    a.set_signed_out_marker(true);
    request_sign_out(&n.home).unwrap();
    let r#gen = a.shared.acct_gen.load(Ordering::SeqCst);
    let line = ops::answer(a, &req(r#"{"op":"entitlement.set","token":"  tok-9 \n"}"#)).await;
    assert_eq!(a.entitlement_token(), "tok-9");
    assert_eq!(
        std::fs::read(n.home.path(ENTITLEMENT_TOKEN_FILE)).unwrap(),
        b"tok-9"
    );
    assert!(!a.is_signed_out_marker());
    assert!(!sign_out_pending(&n.home), "a sign-in ends the request");
    assert_eq!(a.shared.acct_gen.load(Ordering::SeqCst), r#gen + 1);
    let v: serde_json::Value = serde_json::from_slice(&line).unwrap();
    assert_eq!(v["signedIn"], true);
    assert!(!String::from_utf8(line).unwrap().contains("tok-9"));
    // An empty token clears it and its file but keeps the (empty) state.
    ops::answer(a, &req(r#"{"op":"entitlement.set"}"#)).await;
    assert_eq!(a.entitlement_token(), "");
    assert!(!n.home.path(ENTITLEMENT_TOKEN_FILE).exists());
    assert!(!a.signed_in());
}

#[tokio::test]
async fn a_switch_of_bound_account_drops_the_old_entitlement() {
    let n = node(|_, _| {});
    let a = &n.acct;
    a.set_local_account_state_now(Some(signed_in_state("tok-1")));
    let binding = |id: &str| record::Account {
        login_url: "https://login2".into(),
        login_key: Default::default(),
        sub: "sub-x".into(),
        account_id: id.into(),
        provider: String::new(),
    };
    a.sync_local_account_from_binding(Some(&binding("acct_1")));
    assert_eq!(a.entitlement_token(), "tok-1");
    assert_eq!(a.account_status().login_url, "https://login2");
    a.sync_local_account_from_binding(Some(&binding("acct_2")));
    assert_eq!(a.entitlement_token(), "");
    assert!(!n.home.path(ENTITLEMENT_TOKEN_FILE).exists());
    let st = LocalAccountState::decode(&std::fs::read(n.home.path(ACCOUNT_STATE_FILE)).unwrap())
        .unwrap();
    assert_eq!(
        (st.account_id.as_str(), st.provider.as_str()),
        ("acct_2", "google")
    );
    a.sync_local_account_from_binding(None);
}

#[tokio::test]
async fn logout_clears_the_account_revokes_push_devices_and_answers_in_go_shape() {
    let revoked = Arc::new(Mutex::new(Vec::new()));
    let r = Arc::clone(&revoked);
    let n = node(move |_, ao| {
        ao.local.on_push_revoke = Some(PushRevoker(Arc::new(move |ctx: Ctx, acct, ids| {
            r.lock()
                .unwrap()
                .push((acct, ids, ctx.deadline().is_some()));
            Box::pin(async { Err("gateway down".to_owned()) })
        })));
    });
    let a = &n.acct;
    a.set_local_account_state_now(Some(signed_in_state("tok-1")));
    let remote = ops::answer(a, &req(r#"{"op":"account.logout","caller":"remote"}"#)).await;
    assert_eq!(remote, b"{\"error\":\"remote_self_lockout_blocked\"}\n");
    assert!(a.signed_in());
    let line = ops::answer(a, &req(r#"{"op":"account.logout"}"#)).await;
    let st = a.account_status();
    let mesh = a.core.view().mesh_id.clone();
    assert_eq!(
        String::from_utf8(line).unwrap(),
        format!(
            "{{\"signedOut\":true,\"hadAccount\":true,\"meshBound\":false,\"relayMode\":\"zero-relay-anonymous\",\"account\":{{\"bound\":false,\"signedIn\":false,\"meshId\":\"{mesh}\",\"acctGen\":{},\"deleting\":false,\"uplink\":\"{}\"}}}}\n",
            st.acct_gen, st.uplink
        )
    );
    assert_eq!(
        revoked.lock().unwrap().clone(),
        vec![("acct_1".to_owned(), vec!["dev-1".to_owned()], true)]
    );
    assert!(
        n.logs
            .lock()
            .unwrap()
            .iter()
            .any(|l| l == "push revoke on logout: gateway down")
    );
    assert!(!n.home.path(ACCOUNT_STATE_FILE).exists());
    assert!(!n.home.path(ENTITLEMENT_TOKEN_FILE).exists());
    assert_eq!(
        std::fs::read(n.home.path(ACCOUNT_SIGNED_OUT_FILE)).unwrap(),
        b"1\n"
    );
    assert_eq!(a.core.relays().halted(), "signed-out");
    // A second logout had no account.
    let again = ops::answer(a, &req(r#"{"op":"account.logout"}"#)).await;
    assert!(
        String::from_utf8(again)
            .unwrap()
            .starts_with("{\"signedOut\":true,\"meshBound\":false,")
    );
}

#[tokio::test]
async fn a_failed_sign_out_fence_fails_the_logout_after_its_teardown() {
    let n = node(|_, _| {});
    let a = &n.acct;
    a.set_local_account_state_now(Some(signed_in_state("tok-1")));
    // The joiner's fence cannot be written or removed: a non-empty folder stands where login-starts.json goes.
    let fence = n.home.path("login-starts.json");
    std::fs::create_dir_all(fence.join("keep")).unwrap();
    let line = String::from_utf8(ops::answer(a, &req(r#"{"op":"account.logout"}"#)).await).unwrap();
    assert!(
        line.starts_with(r#"{"error":"login-starts.json: "#),
        "the fence's error is the answer: {line}"
    );
    assert!(
        !a.signed_in(),
        "Go tears down before it reports the write error"
    );
    assert!(a.is_signed_out_marker());
    std::fs::remove_dir_all(&fence).unwrap();
}

#[tokio::test]
async fn a_pending_request_signs_out_once_and_a_later_sign_in_ends_it() {
    let n = node(|_, _| {});
    let a = &n.acct;
    a.set_local_account_state_now(Some(signed_in_state("tok-1")));
    a.honour_sign_out_request().await;
    assert!(a.signed_in(), "no request, no sign-out");
    request_sign_out(&n.home).unwrap();
    assert_eq!(
        std::fs::read(n.home.path(SIGNOUT_PENDING_FILE)).unwrap(),
        b"1\n"
    );
    a.honour_sign_out_request().await;
    assert!(!a.signed_in());
    assert!(!sign_out_pending(&n.home));
    // A requested logout with no request left does nothing.
    a.set_local_account_state_now(Some(signed_in_state("tok-2")));
    let (r, ran) = a.account_logout(&Ctx::background(), true).await;
    assert!(r.is_ok() && !ran);
    assert!(a.signed_in());
}

/// Review round 2, P1-a: `beginAccountDeletion` marks the deletion under `acct_save`, so it is ordered with a mesh
/// replacement's fence (`Account::replace_mesh_fenced`, which checks under the same lock): while another holder keeps
/// `acct_save` the start waits, and once it runs the flag and the deletion count rise together. Fails without
/// `acct_save` in `begin_account_deletion` (the deletion is marked while the lock is held) and without the count's
/// raise.
#[test]
fn a_deletion_begins_under_acct_save_and_raises_the_deletion_count() {
    let n = node(|_, _| {});
    let before = n.acct.deletion_epoch();
    let save = n.acct.acct_save();
    let (tx, rx) = std::sync::mpsc::channel();
    let a = Arc::clone(&n.acct);
    let t = std::thread::spawn(move || tx.send(a.begin_account_deletion()));
    assert!(
        rx.recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "the deletion began while acct_save was held"
    );
    assert!(!n.acct.is_account_deleting());
    assert_eq!(n.acct.deletion_epoch(), before);
    drop(save);
    assert_eq!(
        rx.recv_timeout(std::time::Duration::from_secs(20)),
        Ok(true)
    );
    t.join().unwrap().unwrap();
    assert!(n.acct.is_account_deleting());
    assert_eq!(n.acct.deletion_epoch(), before + 1);
    // a second start is refused and raises nothing
    assert!(!n.acct.begin_account_deletion());
    assert_eq!(n.acct.deletion_epoch(), before + 1);
}

#[tokio::test]
async fn the_deletion_hold_is_set_lifted_by_a_sign_in_and_kept_by_a_running_deletion() {
    let n = node(|_, _| {});
    let a = &n.acct;
    assert!(!a.deletion_holds());
    a.set_deletion_hold(true).unwrap();
    assert!(a.deletion_holds());
    assert_eq!(
        std::fs::read(n.home.path(ACCOUNT_DELETED_HOLD_FILE)).unwrap(),
        b"1\n"
    );
    a.lift_deletion_hold();
    assert!(a.deletion_holds(), "signed out: nothing lifts it");
    assert!(a.begin_account_deletion());
    assert!(!a.begin_account_deletion());
    a.shared.deleting.store(false, Ordering::SeqCst);
    a.set_entitlement_token("tok");
    assert!(!a.deletion_holds(), "a sign-in lifts it");
    assert!(!n.home.path(ACCOUNT_DELETED_HOLD_FILE).exists());
    // Without the zero-relay gate there is no hold to keep.
    let off = node(|o, _| o.zero_relay_anonymous = false);
    off.acct.set_deletion_hold(true).unwrap();
    assert!(!off.acct.deletion_holds());
}

#[tokio::test]
async fn the_delete_intent_and_status_read_it_first() {
    let n = node(|_, _| {});
    let a = &n.acct;
    a.set_local_account_state_now(Some(signed_in_state("tok")));
    assert_eq!(a.load_delete_intent().unwrap(), None);
    let intent = DeleteIntent {
        account_id: "acct_del".into(),
        login_url: "https://del".into(),
        started_at_ms: 5,
        remote_deleted: false,
    };
    a.save_delete_intent(&intent).unwrap();
    assert_private(&n.home, DELETE_INTENT_FILE);
    assert_eq!(a.load_delete_intent().unwrap(), Some(intent));
    let st = a.account_status();
    assert!(st.deleting && !st.signed_in);
    assert_eq!(
        (st.account_id.as_str(), st.login_url.as_str()),
        ("acct_del", "https://del")
    );
    std::fs::write(n.home.path(DELETE_INTENT_FILE), b"{bad").unwrap();
    assert!(
        a.load_delete_intent()
            .unwrap_err()
            .starts_with("state: delete_intent.json: ")
    );
    assert!(
        !a.account_status().deleting,
        "an unreadable intent is no intent (hasIntent is false)"
    );
    a.remove_delete_intent().unwrap();
    a.remove_delete_intent().unwrap();
}

#[tokio::test]
async fn files_load_as_go_reads_them() {
    let n = node(|_, _| {});
    std::fs::write(
        n.home.path(ACCOUNT_STATE_FILE),
        b"{\"accountId\":\"acct_9\",\"meshVouched\":true}",
    )
    .unwrap();
    std::fs::write(n.home.path(ENTITLEMENT_TOKEN_FILE), b"\n tok-load \n").unwrap();
    let (st, logs) = state::load_local_account_state(&n.home);
    let st = st.unwrap();
    assert!(logs.is_empty());
    assert_eq!(
        (st.account_id.as_str(), st.entitlement(), st.mesh_vouched),
        ("acct_9", "tok-load".to_owned(), true)
    );
    assert_eq!(load_entitlement_token(Some(&n.home)), "tok-load");
    assert_eq!(load_entitlement_token(None), "");
    // A broken state file is logged and dropped; the token alone still makes a state.
    std::fs::write(n.home.path(ACCOUNT_STATE_FILE), b"{\"accountId\":1}").unwrap();
    let (st, logs) = state::load_local_account_state(&n.home);
    assert_eq!(st.unwrap().account_id, "");
    assert_eq!(logs.len(), 1);
    assert!(logs[0].starts_with(
        "account_state.json: state: account_state.json: json: cannot unmarshal number"
    ));
    std::fs::write(n.home.path(ENTITLEMENT_TOKEN_FILE), b" \n").unwrap();
    std::fs::remove_file(n.home.path(ACCOUNT_STATE_FILE)).unwrap();
    assert!(state::load_local_account_state(&n.home).0.is_none());
}

#[tokio::test]
async fn relay_gate_and_names() {
    let n = node(|_, _| {});
    let a = &n.acct;
    assert_eq!(a.node_name(), "node-a");
    assert!(
        !a.allow_relay_uplinks(),
        "an anonymous node alone in its mesh"
    );
    a.set_entitlement_token(&jwt(r#"{"relayAllowed":false}"#));
    assert!(
        !a.allow_relay_uplinks(),
        "an entitlement that refuses relaying"
    );
    a.set_entitlement_token(&jwt(r#"{"relayAllowed":true}"#));
    assert!(a.allow_relay_uplinks());
    let strict = node(|o, _| o.strict_relay_entitlement = true);
    strict.acct.set_entitlement_token("opaque");
    assert!(!strict.acct.allow_relay_uplinks());
    strict
        .acct
        .set_entitlement_token(&jwt(r#"{"relayAllowed":true,"exp":9}"#));
    assert!(strict.acct.allow_relay_uplinks());
    let open = node(|o, _| o.zero_relay_anonymous = false);
    assert!(open.acct.allow_relay_uplinks());
    // P2-A's gate asks the signed-in policy only for a member of its view.
    assert!(a.core.meant_to_be_reached());
}

#[tokio::test]
async fn push_devices_are_pruned_and_revoked_in_the_background() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let n = node(move |_, ao| {
        ao.local.on_push_revoke = Some(PushRevoker(Arc::new(move |_ctx, acct, ids| {
            let _ = tx.send((acct, ids));
            Box::pin(async { Ok(()) })
        })));
    });
    let a = &n.acct;
    let mut st = signed_in_state("t");
    st.push_device_ids = vec!["d1".into(), "d2".into(), "d3".into()];
    a.set_local_account_state_now(Some(st));
    let (acct, unique) =
        a.prune_local_push_devices(&[" d2 ".into(), "d2".into(), "".into(), "zz".into()]);
    assert_eq!(
        (acct.as_str(), unique.clone()),
        ("acct_1", vec!["d2".to_owned(), "zz".to_owned()])
    );
    assert_eq!(a.account_status().push_devices, vec!["d1", "d3"]);
    a.notify_push_revoke_for_devices_async(&["d1".into()]);
    let got = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got, ("acct_1".to_owned(), vec!["d1".to_owned()]));
    a.notify_push_revoke_for_devices(&Ctx::background(), &["d3".into()])
        .await;
    assert_eq!(rx.recv().await.unwrap().1, vec!["d3".to_owned()]);
    assert!(a.account_status().push_devices.is_empty());
    assert_eq!(a.prune_local_push_devices(&[]), (String::new(), Vec::new()));
}

#[tokio::test]
async fn mesh_join_status_is_held_for_the_joiner() {
    let n = node(|_, _| {});
    let a = &n.acct;
    assert_eq!(a.mesh_join_status(), None);
    let st = goat2_pen_proto::control::answers::AccountMeshJoinStatus {
        state: "joining".into(),
        ..Default::default()
    };
    a.set_mesh_join_status(Some(st.clone()));
    assert_eq!(a.account_status().mesh_join, Some(st.clone()));
    assert_eq!(a.account_join_status(), Some(st), "one store: the joiner's");
    // The joiner's cancel (a sign-out's) clears what account.status reports.
    a.cancel_account_join_non_blocking(true);
    assert_eq!(a.mesh_join_status(), None);
    assert_eq!(a.account_status().mesh_join, None);
}

#[tokio::test]
async fn the_cell_presents_the_token_and_a_rejection_wakes_the_refresh() {
    let n = node(|_, _| {});
    let cell = n.lane.entitlement();
    n.acct.set_entitlement_token("tok-c");
    assert_eq!(cell.token(), "tok-c");
    cell.rejected(403);
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        n.acct.local.cell.rejected.notified(),
    )
    .await
    .unwrap();
    assert!(
        n.logs
            .lock()
            .unwrap()
            .iter()
            .any(|l| l == "uplink rejected with HTTP 403; scheduling entitlement refresh")
    );
}

#[tokio::test]
async fn the_http_push_revoker_signs_each_delete_and_joins_the_errors() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", l.local_addr().unwrap());
    let heads = Arc::new(Mutex::new(Vec::new()));
    let h = Arc::clone(&heads);
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 2048];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = c.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let head = String::from_utf8_lossy(&buf).to_string();
            let status = if head.contains("/dev-gone ") {
                404
            } else if head.contains("/dev-bad ") {
                500
            } else {
                204
            };
            h.lock().unwrap().push(head);
            let body = if status == 500 { " broken \n" } else { "" };
            let out = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = c.write_all(out.as_bytes()).await;
        }
    });
    let id = goat2_pen_proto::identity::PenIdentity::generate().unwrap();
    let sign_pub = *id.sign_pub();
    let clock: crate::runtime::options::Clock =
        Arc::new(|| std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_123));
    let revoke = new_http_push_revoker(&base, Some(id), Some(clock)).unwrap();
    let ids = vec![
        "dev-1".to_owned(),
        "a/b".to_owned(),
        "dev-gone".to_owned(),
        "dev-bad".to_owned(),
    ];
    let err = (revoke.0)(Ctx::background(), "acct_1".into(), ids)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "invalid push device id \"a/b\"\npush unregister dev-bad answered 500: broken"
    );
    let heads = heads.lock().unwrap();
    assert_eq!(heads.len(), 3);
    let first = heads[0].to_ascii_lowercase();
    assert!(
        first.starts_with("delete /v1/push/devices/dev-1 http/1.1\r\n"),
        "{first}"
    );
    assert!(first.contains("x-pen-account-id: acct_1\r\n"));
    assert!(first.contains("x-pen-timestamp: 1700000000123\r\n"));
    let sig = heads[0]
        .split("\r\n")
        .find_map(|l| {
            l.strip_prefix("X-Pen-Signature: ")
                .or_else(|| l.strip_prefix("x-pen-signature: "))
        })
        .unwrap();
    let sig = goat2_pen_proto::identity::decode_b64url(sig).unwrap();
    let msg = b"pen-push/1 unregister\0dev-1\0acct_1\x001700000000123";
    goat2_pen_proto::identity::verify_ed25519(&sign_pub, msg, &sig).unwrap();
}

/// Go's `startUplinks` order (daemon.go:824-852) with `allowRelayUplinks` (account.go:956-968): under strict mode the
/// gate is the entitlement alone (the zero-relay setting and the core's signed-out policy do not open it), and an
/// open gate still halts as `account-deleted` while a deletion runs or its hold is set.
#[tokio::test]
async fn the_relay_start_follows_the_gate_then_the_deletion_hold() {
    use crate::account::RelayStart;
    let strict = node(|o, _| {
        o.strict_relay_entitlement = true;
        o.zero_relay_anonymous = false;
    });
    let a = &strict.acct;
    assert_eq!(
        a.relay_start(),
        RelayStart::Anonymous,
        "strict, no entitlement"
    );
    a.set_entitlement_token(&jwt(r#"{"relayAllowed":true}"#));
    assert!(
        !a.core.allow_relay_uplinks(),
        "the core's signed-out policy refuses under strict mode"
    );
    assert_eq!(
        a.relay_start(),
        RelayStart::Open,
        "strict, an allowing entitlement"
    );
    assert!(a.begin_account_deletion());
    assert_eq!(
        a.relay_start(),
        RelayStart::Open,
        "without the zero-relay gate a deletion holds nothing"
    );

    let gated = node(|_, _| {});
    let g = &gated.acct;
    assert_eq!(
        g.relay_start(),
        RelayStart::Anonymous,
        "anonymous and alone"
    );
    g.set_entitlement_token(&jwt(r#"{"relayAllowed":true}"#));
    assert_eq!(g.relay_start(), RelayStart::Open);
    assert!(g.begin_account_deletion());
    assert_eq!(
        g.relay_start(),
        RelayStart::AccountDeleted,
        "a running deletion"
    );
    g.shared.deleting.store(false, Ordering::SeqCst);
    g.set_deletion_hold(true).unwrap();
    assert_eq!(
        g.relay_start(),
        RelayStart::AccountDeleted,
        "the hold it left"
    );
    g.set_entitlement_token("");
    assert_eq!(
        g.relay_start(),
        RelayStart::Anonymous,
        "the gate is checked first, as Go's"
    );
}
