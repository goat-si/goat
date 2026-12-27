//! Cross-part: a joining node's real account lane (its joiner part, the login client and its member race) joins the
//! account's mesh through members whose admission desk serves kind 0x04 over an in-memory link. The assertion is the
//! one the in-process port of Go `logintest` issues to the joiner's own identity, and the
//! members are bound to that service's login key. D7a keeps a bound member out of `Core::commit_mesh`, so the members
//! admit through the admission part's test store, as its own tests do.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::pipe;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::record::{self, Account as MeshAccount};
use goat2_pen_proto::wire::{ChannelTag, close_code};
use goat2_pen_store::config::Config;
use goat2_pen_store::dirs::Home;
use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_testkit::{LoginOptions, LoginService};
use tokio::time::Instant;

use super::super::protocol::serve_account;
use super::super::store::AccountStore as _;
use super::fixture::{Fx, Setup};
use crate::account::client::{Client, Ctx, OfferedMember, Token};
use crate::account::joiner::{AccountDialer, DialCtx, JoinFail, Reach, check_joined};
use crate::account::{Account, AccountLane, AccountOptions, JoinerOptions};
use crate::membership::{MeshLink, SessionError};
use crate::runtime::{Daemon, Options as RtOptions};

const SUB: &str = "p2g-sub";
const EMAIL: &str = "p2g@example.test";
const WAIT: Duration = Duration::from_secs(20);

/// A dialer whose account sessions are served by the admission desk of the member it holds (the fixture's members share
/// one identity, so the test picks which one answers) on in-memory links; with none it is offline, and mesh sessions
/// are refused as offline.
#[derive(Default)]
struct MemberDialer(std::sync::Mutex<Option<Arc<Fx>>>);

impl MemberDialer {
    fn serve(&self, fx: Option<&Arc<Fx>>) {
        *self.0.lock().unwrap() = fx.cloned();
    }
}

impl AccountDialer for MemberDialer {
    fn open_account<'a>(
        &'a self,
        _c: DialCtx,
        id: &'a Arc<PenIdentity>,
        _r: &'a [String],
        _e: Option<&'a str>,
        node_id: &'a str,
        _noise: [u8; 32],
        _name: &'a str,
        _cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<MeshLink, SessionError>> {
        Box::pin(async move {
            let fx = self.0.lock().unwrap().clone();
            let Some(fx) = fx.filter(|f| f.acct.id.node_id() == node_id) else {
                return Err(SessionError::closed(close_code::OFFLINE));
            };
            let (m, j) = pipe();
            let noise = *id.noise_pub();
            let joiner = id.noise_pub_b64();
            tokio::spawn(async move {
                let a = fx.acct.admission_for(None, "wss://relay.test:443", joiner);
                let _ = serve_account(&m, &noise, &a, Instant::now() + WAIT).await;
            });
            Ok(j as MeshLink)
        })
    }

    fn open_mesh<'a>(
        &'a self,
        _c: DialCtx,
        _id: &'a Arc<PenIdentity>,
        _d: &'a [String],
        _r: &'a [String],
        _e: Option<&'a str>,
        _n: &'a str,
        _noise: [u8; 32],
        _cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<(MeshLink, String), (SessionError, String)>> {
        Box::pin(async { Err((SessionError::closed(close_code::OFFLINE), String::new())) })
    }
}

/// The joining node: a founded solo node on a scratch home with the account lane installed on a daemon.
struct Joiner {
    _dir: tempfile::TempDir,
    id: PenIdentity,
    acct: Arc<Account>,
    _daemon: Daemon,
}

fn joiner(dialer: Arc<MemberDialer>) -> Joiner {
    let dir = tempfile::Builder::new()
        .prefix("p2g-cross-")
        .tempdir()
        .unwrap();
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let (id, _) = home.ensure_identity().unwrap();
    let mut c = Config {
        name: "node-b".into(),
        ..Config::default()
    };
    c.set_relays(&["wss://relay.test".to_owned()]);
    home.save_config(&c).unwrap();
    MeshFile::found(&home, record::EPOCH_SHARED, &id, "node-b", now_ms()).unwrap();
    let mut o = RtOptions::new(home.clone());
    o.log = Arc::new(|_| {});
    let mut d = Daemon::new(o).unwrap();
    let lane = AccountLane::new(AccountOptions {
        joiner: JoinerOptions {
            dialer: Some(dialer),
            ..JoinerOptions::default()
        },
        ..AccountOptions::default()
    });
    d.install(&lane).unwrap();
    Joiner {
        _dir: dir,
        id,
        acct: lane.node().unwrap(),
        _daemon: d,
    }
}

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// A member bound to the login service's key (`tok`'s), locked or not, at the wall clock.
fn member(svc: &LoginService, tok: &Token, unlocked: bool) -> Arc<Fx> {
    Arc::new(Fx::new(Setup {
        unlocked,
        at: now_ms(),
        binding: Some(MeshAccount {
            login_url: svc.url.clone(),
            login_key: tok.login_key.mesh_key(),
            sub: SUB.into(),
            account_id: String::new(),
            provider: String::new(),
        }),
        ..Setup::default()
    }))
}

fn offered(fx: &Fx) -> OfferedMember {
    OfferedMember {
        device_kind: String::new(),
        node_id: fx.acct.id.node_id(),
        sign_pub: fx.acct.id.sign_pub_b64(),
        noise_pub: fx.acct.id.noise_pub_b64(),
        name: "node-a".into(),
    }
}

/// The device flow of the login client for `id` against `svc` (auto-approved): the token with its assertion.
async fn sign_in(svc: &LoginService, id: &PenIdentity) -> Token {
    let c = Client::new(&svc.url);
    let ctx = Ctx::background().with_timeout(WAIT);
    let st = c.start(&ctx, Some(id), "node-b").await.unwrap();
    c.wait(&ctx, id, &st).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_joiner_joins_through_a_members_admission_desk_with_a_login_service_assertion() {
    let svc = LoginService::start(LoginOptions::approving(&format!("{SUB},{EMAIL}")));
    let dialer = Arc::new(MemberDialer::default());
    let j = joiner(Arc::clone(&dialer));
    let tok = sign_in(&svc, &j.id).await;
    let a = tok
        .assertion
        .clone()
        .expect("the token carries an assertion");
    assert_eq!(a.claims.sub, SUB);
    assert_eq!(
        a.claims.sign_pub,
        j.id.sign_pub_b64(),
        "issued to the joiner's own keys"
    );
    let open = member(&svc, &tok, true);
    let locked = member(&svc, &tok, false);
    let reach = || {
        Reach::new(
            vec!["wss://relay.test".into()],
            None,
            Cancel::new(),
            Some(Instant::now() + WAIT),
        )
    };

    // An unlocked member admits at once and sends its set; the set makes the joiner a member.
    dialer.serve(Some(&open));
    let (out, by) = j
        .acct
        .account_join(&reach(), "node-b", Some(&a), &[offered(&open)])
        .await;
    let out = out.unwrap();
    assert_eq!(by.node_id, open.acct.id.node_id());
    assert!(out.queued_id.is_empty());
    assert_eq!(out.mesh_id, open.store.mesh_id());
    assert_eq!(out.records.len(), open.set().len());
    assert!(open.store.view().members.contains_key(&j.id.sign_pub_b64()));
    let mut set = check_joined(
        ChannelTag::Release,
        &j.id.sign_pub_b64(),
        &out.mesh_id,
        &out.records,
    )
    .unwrap();
    assert!(set.view().members.contains_key(&j.id.sign_pub_b64()));

    // A locked member queues the request with a QR challenge, sent only to the joining machine.
    dialer.serve(Some(&locked));
    let (out, by) = j
        .acct
        .account_join(&reach(), "node-b", Some(&a), &[offered(&locked)])
        .await;
    let out = out.unwrap();
    assert_eq!(by.node_id, locked.acct.id.node_id());
    assert_eq!(out.queued_id, j.id.fingerprint()[..9]);
    assert_eq!(out.queued_by, "node-a");
    assert!(out.records.is_empty());
    assert_eq!(out.qr_approver_node_id, locked.acct.id.node_id());
    assert_eq!(out.qr_challenge.len(), 22);
    assert_eq!(locked.acct.admission.pending.all(now_ms()).len(), 1);

    // A member bound to another login key refuses the assertion.
    let other = Arc::new(Fx::new(Setup {
        at: now_ms(),
        ..Setup::default()
    }));
    dialer.serve(Some(&other));
    let (out, _) = j
        .acct
        .account_join(&reach(), "node-b", Some(&a), &[offered(&other)])
        .await;
    assert!(matches!(out, Err(JoinFail::Refused { .. })), "{out:?}");

    // No member online: Go's ErrNoMemberOnline.
    dialer.serve(None);
    let (out, _) = j
        .acct
        .account_join(&reach(), "node-b", Some(&a), &[offered(&open)])
        .await;
    assert_eq!(out.unwrap_err(), JoinFail::NoMemberOnline);
}
