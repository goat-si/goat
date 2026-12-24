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
use super::dial::{AccountDialer, DialCtx};
use super::seams::{LoginErr, Seams, StateGuard};
use crate::account::admission::{AccountOutcome, PendingStatus};
use crate::account::client::{
    Account as TokenAccount, EntitlementRefreshResult, FleetResetResult, RegisterResult, Sentinel,
    Start, Token, VouchResult,
};
use crate::account::local::{DeleteIntent, LocalAccountState};
use crate::account::{Account, AccountLane, AccountOptions};
use crate::membership::{JoinError, MembershipLane, MembershipOptions, MeshLink, SessionError};
use crate::runtime::{Daemon, Options as RtOptions};
use goat2_pen_proto::control::answers::AccountStatus;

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
    /// Only this device code waits for the release (none: every code).
    pub gated_code: Mutex<Option<String>>,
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
    pub fleet_resets: AtomicUsize,
    /// Runs while a fleet reset waits for the service's answer.
    pub reset_hook: Mutex<Option<super::Hook>>,
    pub pending_asks: AtomicUsize,
    pub pending_status: Mutex<Option<Result<PendingStatus, JoinError>>>,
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

/// An unsigned entitlement JWT whose claims allow relaying (the tests read claims, never signatures).
pub(crate) fn relay_jwt() -> String {
    use base64::Engine as _;
    let claims = br#"{"exp":4102444800,"relayAllowed":true}"#;
    format!(
        "eyJhbGciOiJFZERTQSJ9.{}.sig",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims)
    )
}

/// A token for `account` (no mesh offered unless set).
pub(crate) fn token(account: &str) -> Token {
    Token {
        account: TokenAccount {
            account_id: account.into(),
            sub: format!("sub-{account}"),
            email: "person@example.com".into(),
            ..Default::default()
        },
        entitlement: "onboarding.jwt.token".into(),
        ..Token::default()
    }
}

impl Seams for Fake {
    fn account_status(&self, _a: &Account) -> AccountStatus {
        let l = lock(&self.local);
        AccountStatus {
            bound: l.is_some(),
            account_id: l.as_ref().map(|l| l.account_id.clone()).unwrap_or_default(),
            login_url: l.as_ref().map(|l| l.login_url.clone()).unwrap_or_default(),
            ..AccountStatus::default()
        }
    }
    fn resolve_login_url(&self, _a: &Account, over: &str, saved: &str) -> String {
        [over, saved, "https://login.test"]
            .iter()
            .map(|s| s.trim().trim_end_matches('/'))
            .find(|s| !s.is_empty())
            .unwrap_or_default()
            .to_owned()
    }
    fn valid_push_gateway_url(&self, _a: &Account, raw: &str) -> Result<String, String> {
        Ok(raw.to_owned())
    }
    fn node_name(&self, _a: &Account) -> String {
        "node-a".into()
    }
    fn start_with_intent<'a>(
        &'a self,
        _a: &'a Account,
        _u: &'a str,
        _n: &'a str,
        provider: &'a str,
        _intent: &'a str,
    ) -> BoxFuture<'a, Result<Start, LoginErr>> {
        Box::pin(async move {
            self.starts.fetch_add(1, Ordering::SeqCst);
            let hook = lock(&self.start_hook).clone();
            if let Some(h) = hook {
                h();
            }
            Ok(Start {
                device_code: format!(" {} ", lock(&self.start_code)).into(),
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
        st: &'a Start,
        deadline: Instant,
    ) -> BoxFuture<'a, Result<Token, LoginErr>> {
        Box::pin(async move {
            self.waits.fetch_add(1, Ordering::SeqCst);
            let gated = lock(&self.gated_code)
                .as_ref()
                .is_none_or(|c| *c == *st.device_code);
            if let Some(r) = self.release.as_ref().filter(|_| gated) {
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
                q.front()
                    .cloned()
                    .unwrap_or(Err(LoginErr::sentinel(Sentinel::Expired)))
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
                entitlement: lock(&self.register_ent).as_str().into(),
                ..RegisterResult::default()
            })
        })
    }
    fn refresh_entitlement<'a>(
        &'a self,
        _a: &'a Account,
        _u: &'a str,
        _id: &'a str,
    ) -> BoxFuture<'a, Result<EntitlementRefreshResult, LoginErr>> {
        Box::pin(async { Ok(EntitlementRefreshResult::default()) })
    }
    fn fleet_reset<'a>(
        &'a self,
        _a: &'a Account,
        _u: &'a str,
        _as: &'a Assertion,
        _old: &'a str,
        new: &'a str,
        _n: &'a str,
        _code: &'a str,
    ) -> BoxFuture<'a, Result<FleetResetResult, LoginErr>> {
        Box::pin(async move {
            self.fleet_resets.fetch_add(1, Ordering::SeqCst);
            let hook = lock(&self.reset_hook).clone();
            if let Some(h) = hook {
                h();
            }
            Ok(FleetResetResult {
                ok: true,
                mesh_id: new.into(),
                ..FleetResetResult::default()
            })
        })
    }
    fn check_pending<'a>(
        &'a self,
        _a: &'a Account,
        _l: MeshLink,
        _d: Instant,
    ) -> BoxFuture<'a, Result<PendingStatus, JoinError>> {
        Box::pin(async move {
            self.pending_asks.fetch_add(1, Ordering::SeqCst);
            lock(&self.pending_status)
                .clone()
                .unwrap_or(Err(JoinError::Session(SessionError::other(
                    "no answer set",
                ))))
        })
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
                    ..VouchResult::default()
                }))
        })
    }
    fn set_local_account_state(
        &self,
        a: &Account,
        ctx: &Cancel,
        st: &LocalAccountState,
    ) -> Result<(), LoginErr> {
        if ctx.is_cancelled() {
            return Err(LoginErr::Forgotten);
        }
        if a.is_account_deleting() {
            return Err(LoginErr::account_deleting());
        }
        self.sets.fetch_add(1, Ordering::SeqCst);
        *lock(&self.local) = Some(st.clone());
        Ok(())
    }
    fn set_local_account_state_guarded(
        &self,
        a: &Account,
        ctx: &Cancel,
        st: &LocalAccountState,
        guard: StateGuard<'_>,
    ) -> Result<(), LoginErr> {
        guard()?;
        self.set_local_account_state(a, ctx, st)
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
    fn entitlement_token(&self, _a: &Account) -> Zeroizing<String> {
        let l = lock(&self.local);
        Zeroizing::new(
            l.as_ref()
                .map(|l| String::from_utf8_lossy(&l.entitlement_raw).into_owned())
                .unwrap_or_default(),
        )
    }
    fn local_account(&self, _a: &Account) -> Option<LocalAccountState> {
        lock(&self.local).clone()
    }
    fn clear_push_device_ids(&self, _a: &Account) {
        if let Some(l) = lock(&self.local).as_mut() {
            l.push_device_ids.clear();
        }
    }
    fn clear_local_account_locked(&self, _a: &Account) {
        *lock(&self.local) = None;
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
    fn signed_in(&self, _a: &Account) -> bool {
        lock(&self.local).is_some()
    }
    fn deletion_holds(&self, _a: &Account) -> bool {
        self.hold.load(Ordering::SeqCst)
    }
    fn is_signed_out_marker(&self, _a: &Account) -> bool {
        false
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
        _ctx: &'a Cancel,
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
    fn close_all_account_sessions<'a>(&'a self, _a: &'a Account) -> BoxFuture<'a, usize> {
        Box::pin(async { 0 })
    }
    fn cancel_all_live_invites(&self, _a: &Account, _now: i64) -> Result<usize, String> {
        Ok(usize::from(self.any_live.swap(false, Ordering::SeqCst)))
    }
    fn has_active_code_joins(&self, _a: &Account) -> bool {
        false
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
    /// The close code of an account dial that reaches a member which then goes away (0: the dial opens).
    pub account_code: std::sync::atomic::AtomicU16,
}

impl PipeDialer {
    pub(crate) fn new() -> Self {
        PipeDialer {
            offline: AtomicBool::new(false),
            dials: AtomicUsize::new(0),
            mesh_code: goat2_pen_proto::wire::close_code::OFFLINE,
            account_code: Default::default(),
        }
    }
}

impl AccountDialer for PipeDialer {
    fn open_account<'a>(
        &'a self,
        _c: DialCtx,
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
            match self.account_code.load(Ordering::SeqCst) {
                0 => {}
                1 => return Err(SessionError::other("unexpected EOF")),
                code => return Err(SessionError::closed(code)),
            }
            let (a, _b) = pipe();
            Ok(a as MeshLink)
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
    node_with(fake, dialer, tune, &[])
}

/// [`node`] that may be bound to an account: it keeps account records and has a membership.
pub(crate) fn bindable_node(fake: Fake) -> Node {
    bindable_node_with(fake, |_| {})
}

pub(crate) fn bindable_node_with(fake: Fake, tune: impl FnOnce(&mut Options)) -> Node {
    let ml = MembershipLane::new(MembershipOptions::default());
    let n = build(fake, None, tune, &[&ml], true);
    let m = ml.node().unwrap();
    m.set_account_hooks(n.acct.membership_hooks()).unwrap();
    n.acct.hooks.set_membership(m).unwrap();
    n
}

/// [`node`] with `extra` lanes installed before the account lane (test drivers for the runtime's ports).
pub(crate) fn node_with(
    fake: Fake,
    dialer: Option<Arc<dyn AccountDialer>>,
    tune: impl FnOnce(&mut Options),
    extra: &[&dyn crate::runtime::Lane],
) -> Node {
    build(fake, dialer, tune, extra, false)
}

fn build(
    fake: Fake,
    dialer: Option<Arc<dyn AccountDialer>>,
    tune: impl FnOnce(&mut Options),
    extra: &[&dyn crate::runtime::Lane],
    honour_accounts: bool,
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
    o.honour_accounts = honour_accounts;
    let mut d = Daemon::new(o).unwrap();
    for l in extra {
        d.install(*l).unwrap();
    }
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
