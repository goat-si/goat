//! Test doubles of the seams and the dialer, and a node built on a scratch home (never a live data home) for the
//! joiner's unit tests.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::pipe;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::login::Assertion;
use goat2_pen_proto::mesh::record::{self, Account as MeshAccount};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::forgets::PendingForget;
use goat2_pen_store::mesh_file::MeshFile;
use tokio::sync::watch;
use tokio::time::Instant;
use zeroize::Zeroizing;

use super::Options;
use super::dial::AccountDialer;
use super::seams::{
    AccountOutcome, AccountStatusView, DeleteIntent, EntitlementRefresh, LocalAccountState,
    LoginErr, RegisterResult, Seams, Start, StateGuard, Token, VouchResult,
};
use crate::account::{Account, AccountLane, AccountOptions};
use crate::membership::{JoinError, MeshLink, SessionError};
use crate::runtime::{Core, Daemon, Options as RtOptions};

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The seams' doubles. Every answer is set by the test; every call is counted.
#[derive(Default)]
pub(crate) struct Fake {
    pub starts: AtomicUsize,
    pub start_code: Mutex<String>,
    pub start_expires_in: Mutex<i64>,
    pub start_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    pub waits: AtomicUsize,
    /// The answer of each poll in order; the last one repeats.
    pub wait_results: Mutex<VecDeque<Result<Token, LoginErr>>>,
    /// The poll is answered only once released (`true`).
    pub release: Option<watch::Sender<bool>>,
    /// The poll already left: its answer is read even after the deadline.
    pub poll_in_flight: AtomicBool,
    pub registers: AtomicUsize,
    pub register_ent: Mutex<String>,
    pub local: Mutex<Option<LocalAccountState>>,
    pub sets: AtomicUsize,
    pub binds: Mutex<Vec<MeshAccount>>,
    pub intent: Mutex<Option<DeleteIntent>>,
    pub intent_saves: AtomicUsize,
    pub deletes: AtomicUsize,
    pub delete_result: Mutex<Option<LoginErr>>,
    pub hold: AtomicBool,
    pub hold_err: Mutex<Option<String>>,
    pub unbinds: AtomicUsize,
    pub any_live: AtomicBool,
    pub forgets: Mutex<Vec<PendingForget>>,
    pub join_outcome: Mutex<Option<Result<AccountOutcome, JoinError>>>,
    pub qr_outcome: Mutex<Option<Result<AccountOutcome, JoinError>>>,
    pub vouches: Mutex<Vec<String>>,
    pub vouch_results: Mutex<VecDeque<Result<VouchResult, LoginErr>>>,
    pub vouch_gate: Option<watch::Sender<bool>>,
    pub vouch_busy: AtomicUsize,
    pub vouch_max: AtomicUsize,
    pub push_configured: AtomicBool,
    pub pushed: Mutex<Vec<String>>,
}

impl Fake {
    pub(crate) fn new() -> Self {
        let f = Fake::default();
        *lock(&f.start_code) = "dev-code".into();
        *lock(&f.start_expires_in) = 600;
        f
    }

    /// A double whose polls wait for [`Fake::release_polls`].
    pub(crate) fn gated() -> Self {
        Fake {
            release: Some(watch::channel(false).0),
            ..Fake::new()
        }
    }

    pub(crate) fn release_polls(&self) {
        if let Some(r) = &self.release {
            r.send_replace(true);
        }
    }

    pub(crate) fn answer(&self, r: Result<Token, LoginErr>) {
        lock(&self.wait_results).push_back(r);
    }
}

/// A token for `account` (no mesh offered unless set).
pub(crate) fn token(account: &str) -> Token {
    Token {
        account: super::seams::TokenAccount {
            account_id: account.into(),
            sub: format!("sub-{account}"),
            email: "person@example.com".into(),
            ..Default::default()
        },
        entitlement: Zeroizing::new("onboarding.jwt.token".into()),
        ..Token::default()
    }
}

impl Seams for Fake {
    fn account_status(&self, _a: &Account) -> Result<AccountStatusView, String> {
        let l = lock(&self.local);
        let id = l.as_ref().map(|l| l.account_id.clone()).unwrap_or_default();
        Ok(AccountStatusView {
            json: format!(r#"{{"bound":{},"accountId":"{id}"}}"#, l.is_some()).into_bytes(),
            account_id: id,
            login_url: l.as_ref().map(|l| l.login_url.clone()).unwrap_or_default(),
            early_access: None,
        })
    }
    fn resolve_login_url(&self, _a: &Account, over: &str, saved: &str) -> Result<String, String> {
        Ok([over, saved, "https://login.test"]
            .iter()
            .map(|s| s.trim().trim_end_matches('/'))
            .find(|s| !s.is_empty())
            .unwrap_or_default()
            .to_owned())
    }
    fn valid_push_gateway_url(&self, _a: &Account, raw: &str) -> Result<String, String> {
        Ok(raw.to_owned())
    }
    fn node_name(&self, _a: &Account) -> Result<String, String> {
        Ok("node-a".into())
    }
    fn start_with_provider<'a>(
        &'a self,
        _a: &'a Account,
        _u: &'a str,
        _n: &'a str,
        provider: &'a str,
    ) -> BoxFuture<'a, Result<Start, LoginErr>> {
        Box::pin(async move {
            self.starts.fetch_add(1, Ordering::SeqCst);
            let hook = lock(&self.start_hook).clone();
            if let Some(h) = hook {
                h();
            }
            Ok(Start {
                device_code: format!(" {} ", lock(&self.start_code)),
                user_code: "USER-CODE".into(),
                verification_uri: "https://login.test/device".into(),
                provider: provider.into(),
                interval: 1,
                expires_in: *lock(&self.start_expires_in),
                ..Start::default()
            })
        })
    }
    fn wait<'a>(
        &'a self,
        _a: &'a Account,
        _u: &'a str,
        _st: &'a Start,
        deadline: Instant,
    ) -> BoxFuture<'a, Result<Token, LoginErr>> {
        Box::pin(async move {
            self.waits.fetch_add(1, Ordering::SeqCst);
            if let Some(r) = &self.release {
                let mut rx = r.subscribe();
                let released = rx.wait_for(|v| *v);
                if self.poll_in_flight.load(Ordering::SeqCst) {
                    let _ = released.await;
                } else {
                    tokio::select! {
                        _ = released => {}
                        () = tokio::time::sleep_until(deadline) => return Err(LoginErr::DeadlineExceeded),
                    }
                }
            }
            let mut q = lock(&self.wait_results);
            if q.len() > 1 {
                q.pop_front().unwrap()
            } else {
                q.front().cloned().unwrap_or(Err(LoginErr::Expired))
            }
        })
    }
    fn register_with_result<'a>(
        &'a self,
        _a: &'a Account,
        _u: &'a str,
        _as: Option<&'a Assertion>,
        _m: &'a str,
    ) -> BoxFuture<'a, Result<RegisterResult, LoginErr>> {
        Box::pin(async move {
            self.registers.fetch_add(1, Ordering::SeqCst);
            Ok(RegisterResult {
                entitlement: Zeroizing::new(lock(&self.register_ent).clone()),
            })
        })
    }
    fn refresh_entitlement<'a>(
        &'a self,
        _a: &'a Account,
        _u: &'a str,
        _id: &'a str,
    ) -> BoxFuture<'a, Result<EntitlementRefresh, LoginErr>> {
        Box::pin(async { Ok(EntitlementRefresh::default()) })
    }
    fn delete_account<'a>(
        &'a self,
        _a: &'a Account,
        _u: &'a str,
        _id: &'a str,
    ) -> BoxFuture<'a, Result<(), LoginErr>> {
        Box::pin(async move {
            self.deletes.fetch_add(1, Ordering::SeqCst);
            lock(&self.delete_result).clone().map_or(Ok(()), Err)
        })
    }
    fn vouch<'a>(
        &'a self,
        _a: &'a Account,
        _u: &'a str,
        _acct: &'a str,
        mesh_id: &'a str,
        sign_pub: [u8; 32],
        _noise: [u8; 32],
        _name: &'a str,
    ) -> BoxFuture<'a, Result<VouchResult, LoginErr>> {
        Box::pin(async move {
            let n = goat2_pen_proto::identity::node_id(&sign_pub);
            lock(&self.vouches).push(n.clone());
            let busy = self.vouch_busy.fetch_add(1, Ordering::SeqCst) + 1;
            self.vouch_max.fetch_max(busy, Ordering::SeqCst);
            if let Some(g) = &self.vouch_gate {
                let _ = g.subscribe().wait_for(|v| *v).await;
            }
            self.vouch_busy.fetch_sub(1, Ordering::SeqCst);
            lock(&self.vouch_results)
                .pop_front()
                .unwrap_or(Ok(VouchResult {
                    node_id: n,
                    mesh_id: mesh_id.into(),
                }))
        })
    }
    fn set_local_account_state(
        &self,
        a: &Account,
        cancelled: bool,
        st: &LocalAccountState,
    ) -> Result<(), LoginErr> {
        if cancelled {
            return Err(LoginErr::Forgotten);
        }
        if a.is_account_deleting() {
            return Err(LoginErr::AccountDeleting);
        }
        self.sets.fetch_add(1, Ordering::SeqCst);
        *lock(&self.local) = Some(st.clone());
        Ok(())
    }
    fn set_local_account_state_guarded(
        &self,
        a: &Account,
        cancelled: bool,
        st: &LocalAccountState,
        guard: StateGuard<'_>,
    ) -> Result<(), LoginErr> {
        guard()?;
        self.set_local_account_state(a, cancelled, st)
    }
    fn load_delete_intent(&self, _a: &Account) -> Result<Option<DeleteIntent>, String> {
        Ok(lock(&self.intent).clone())
    }
    fn save_delete_intent(&self, _a: &Account, i: &DeleteIntent) -> Result<(), String> {
        self.intent_saves.fetch_add(1, Ordering::SeqCst);
        *lock(&self.intent) = Some(i.clone());
        Ok(())
    }
    fn remove_delete_intent(&self, _a: &Account) -> Result<(), String> {
        *lock(&self.intent) = None;
        Ok(())
    }
    fn entitlement_token(&self, _a: &Account) -> Result<Zeroizing<String>, String> {
        let l = lock(&self.local);
        Ok(Zeroizing::new(
            l.as_ref()
                .map(|l| String::from_utf8_lossy(&l.entitlement_raw).into_owned())
                .unwrap_or_default(),
        ))
    }
    fn entitlement_allows_relay(&self, raw: &str) -> Result<bool, String> {
        Ok(raw.starts_with("allowed"))
    }
    fn entitlement_refuses_relay(&self, raw: &str) -> Result<bool, String> {
        Ok(!raw.starts_with("allowed"))
    }
    fn local_account(&self, _a: &Account) -> Result<Option<LocalAccountState>, String> {
        Ok(lock(&self.local).clone())
    }
    fn clear_push_device_ids(&self, _a: &Account) -> Result<(), String> {
        if let Some(l) = lock(&self.local).as_mut() {
            l.push_device_ids.clear();
        }
        Ok(())
    }
    fn clear_local_account_locked(&self, _a: &Account) -> Result<(), String> {
        *lock(&self.local) = None;
        Ok(())
    }
    fn persist_local_account_state_none(&self, _a: &Account) -> Result<(), String> {
        Ok(())
    }
    fn persist_entitlement_token_none(&self, _a: &Account) -> Result<(), String> {
        Ok(())
    }
    fn set_deletion_hold(&self, _a: &Account, on: bool) -> Result<(), String> {
        if on && let Some(e) = lock(&self.hold_err).clone() {
            return Err(e);
        }
        self.hold.store(on, Ordering::SeqCst);
        Ok(())
    }
    fn signed_in(&self, _a: &Account) -> Result<bool, String> {
        Ok(lock(&self.local).is_some())
    }
    fn deletion_holds(&self, _a: &Account) -> Result<bool, String> {
        Ok(self.hold.load(Ordering::SeqCst))
    }
    fn is_signed_out_marker(&self, _a: &Account) -> Result<bool, String> {
        Ok(false)
    }
    fn push_revoker_configured(&self, _a: &Account) -> bool {
        self.push_configured.load(Ordering::SeqCst)
    }
    fn on_push_revoke<'a>(
        &'a self,
        _a: &'a Account,
        _id: &'a str,
        devices: &'a [String],
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            lock(&self.pushed).extend(devices.iter().cloned());
            Ok(())
        })
    }
    fn forget_relay_reached_up(&self, _a: &Account) -> Result<(), String> {
        Ok(())
    }
    fn mesh_account_join<'a>(
        &'a self,
        _a: &'a Account,
        _l: MeshLink,
        _n: &'a str,
        _as: &'a [u8],
        _d: Instant,
    ) -> BoxFuture<'a, Result<AccountOutcome, JoinError>> {
        Box::pin(async move {
            lock(&self.join_outcome)
                .clone()
                .unwrap_or(Err(JoinError::Session(SessionError::other(
                    "no outcome set",
                ))))
        })
    }
    fn refresh_account_qr<'a>(
        &'a self,
        _a: &'a Account,
        _l: MeshLink,
        _d: Instant,
    ) -> BoxFuture<'a, Result<AccountOutcome, JoinError>> {
        Box::pin(async move {
            lock(&self.qr_outcome)
                .clone()
                .unwrap_or(Err(JoinError::Session(SessionError::other(
                    "no outcome set",
                ))))
        })
    }
    fn unbind_account<'a>(&'a self, _a: &'a Account) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.unbinds.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
    fn bind_account_and_apply<'a>(
        &'a self,
        _a: &'a Account,
        b: &'a MeshAccount,
        _st: &'a LocalAccountState,
    ) -> BoxFuture<'a, Result<(), LoginErr>> {
        Box::pin(async move {
            lock(&self.binds).push(b.clone());
            Ok(())
        })
    }
    fn pending_clear_all(&self, _a: &Account) -> Result<usize, String> {
        Ok(0)
    }
    fn forgets_clear_all(&self, _a: &Account) -> Result<usize, String> {
        Ok(std::mem::take(&mut *lock(&self.forgets)).len())
    }
    fn forgets_add(&self, _a: &Account, list: Vec<PendingForget>) -> Result<(), String> {
        lock(&self.forgets).extend(list);
        Ok(())
    }
    fn close_all_account_sessions(&self, _a: &Account) -> Result<usize, String> {
        Ok(0)
    }
    fn cancel_all_live_invites(&self, _a: &Account, _now: i64) -> Result<usize, String> {
        Ok(usize::from(self.any_live.swap(false, Ordering::SeqCst)))
    }
    fn has_active_code_joins(&self, _a: &Account) -> Result<bool, String> {
        Ok(false)
    }
    fn invites_any_live(&self, _a: &Account, _now: i64) -> bool {
        self.any_live.load(Ordering::SeqCst)
    }
}

/// A dialer whose account sessions open on in-memory pipes (each answered by the join seams), and whose mesh
/// sessions are refused with `mesh_code`.
pub(crate) struct PipeDialer {
    pub offline: AtomicBool,
    pub dials: AtomicUsize,
    pub mesh_code: u16,
}

impl PipeDialer {
    pub(crate) fn new() -> Self {
        PipeDialer {
            offline: AtomicBool::new(false),
            dials: AtomicUsize::new(0),
            mesh_code: goat2_pen_proto::wire::close_code::OFFLINE,
        }
    }
}

impl AccountDialer for PipeDialer {
    fn open_account<'a>(
        &'a self,
        _c: &'a Arc<Core>,
        _id: &'a Arc<PenIdentity>,
        _r: &'a [String],
        _e: Option<&'a str>,
        _n: &'a str,
        _noise: [u8; 32],
        _name: &'a str,
        _cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<MeshLink, SessionError>> {
        Box::pin(async move {
            self.dials.fetch_add(1, Ordering::SeqCst);
            if self.offline.load(Ordering::SeqCst) {
                return Err(SessionError::closed(
                    goat2_pen_proto::wire::close_code::OFFLINE,
                ));
            }
            let (a, _b) = pipe();
            Ok(a as MeshLink)
        })
    }
    fn open_mesh<'a>(
        &'a self,
        _c: &'a Arc<Core>,
        _id: &'a Arc<PenIdentity>,
        _d: &'a [String],
        _r: &'a [String],
        _e: Option<&'a str>,
        _n: &'a str,
        _noise: [u8; 32],
        _cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<(MeshLink, String), (SessionError, String)>> {
        Box::pin(async move { Err((SessionError::closed(self.mesh_code), String::new())) })
    }
}

/// A node on a scratch home with this part's doubles.
pub(crate) struct Node {
    pub _dir: tempfile::TempDir,
    pub home: Home,
    pub acct: Arc<Account>,
    pub fake: Arc<Fake>,
    _daemon: Daemon,
}

/// A founded solo node with one relay, the doubles `fake` and `dialer`, and `tune` applied to the part's options.
pub(crate) fn node(
    fake: Fake,
    dialer: Option<Arc<dyn AccountDialer>>,
    tune: impl FnOnce(&mut Options),
) -> Node {
    let dir = tempfile::Builder::new().prefix("p2g-").tempdir().unwrap();
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let (id, _) = home.ensure_identity().unwrap();
    let mut c = Config {
        name: "node-a".into(),
        ..Config::default()
    };
    c.set_relays(&["wss://relay.test".to_owned()]);
    home.save_config(&c).unwrap();
    MeshFile::found(
        &home,
        record::EPOCH_SHARED,
        &id,
        "node-a",
        1_700_000_000_000,
    )
    .unwrap();
    let mut o = RtOptions::new(home.clone());
    o.log = Arc::new(|_| {});
    let mut d = Daemon::new(o).unwrap();
    let fake = Arc::new(fake);
    let mut jo = Options {
        seams: Some(Arc::clone(&fake) as Arc<dyn Seams>),
        dialer: Some(dialer.unwrap_or_else(|| Arc::new(PipeDialer::new()))),
        account_join_retry: std::time::Duration::from_millis(20),
        ..Options::default()
    };
    tune(&mut jo);
    let lane = AccountLane::new(AccountOptions {
        joiner: jo,
        ..AccountOptions::default()
    });
    d.install(&lane).unwrap();
    Node {
        _dir: dir,
        home,
        acct: lane.node().unwrap(),
        fake,
        _daemon: d,
    }
}
