//! A fleet reset (`pen/internal/daemon/fleet_reset.go`, issue #7089): it makes this machine's mesh the account's fleet
//! when the machines of the old one are gone, and shows on a machine of an old fleet who took the account away.
//!
//! A reset needs its own sign-in ([`INTENT_FLEET_RESET`]), a typed phrase and, when the account has them, a recovery
//! code. The service then takes the account away from the old fleet's machines, so nothing here may ask for it unless this
//! machine can bind its mesh right after.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::control::answers::{AccountLoginResult, FleetDisplaced};
use goat2_pen_proto::control::{Secret, go_quote};
use goat2_pen_proto::login::{AssertionBody, PROVIDER_GOOGLE};
use goat2_pen_proto::mesh::record::{Account as MeshAccount, RecordFields, TYPE_ACCOUNT};
use goat2_pen_proto::strictjson::{Fields, Value};
use goat2_pen_store::account_state::LOGIN_FILE;
use tokio::time::Instant;

use super::flights::{Redeemed, device_login_key, login_start_key};
use super::join_flow::TokenCopy;
use super::login::{build_local_account_state, under};
use super::seams::LoginErr;
use super::status::{AccountMeshJoinStatus, count, join_status};
use crate::account::Account;
use crate::account::admission::StoreError;
use crate::account::client::{
    ClientError, DisplacedError, FLEET_RESET_CONFIRM_PHRASE, FleetResetError, INTENT_FLEET_RESET,
    Sentinel, Start, fleet_reset_code,
};
use crate::membership::OutgoingJoin;

/// The codes this machine adds to the service's own ([`fleet_reset_code`]). The host maps them exactly.
///
/// This machine cannot do it now; nothing changed.
pub(crate) const BLOCKED: &str = "fleet_reset_blocked";
/// The person has not confirmed the sign-in yet; ask again.
pub(crate) const WAITING: &str = "fleet_reset_waiting";
/// The sign-in is used up; start the reset again.
pub(crate) const SIGN_IN: &str = "fleet_reset_sign_in";
/// The service did it; this mesh is not bound yet.
pub(crate) const BIND_PENDING: &str = "fleet_reset_bind_pending";
/// The service may have done it.
pub(crate) const ANSWER_LOST: &str = "fleet_reset_answer_lost";

/// Says that the service made `meshId` the fleet of `accountId` and this machine has yet to bind it. It holds no secret
/// and binds nothing by itself: only the live sign-in of that reset, or a new one, can.
const PENDING_FILE: &str = "fleet-reset-pending.json";
const DISPLACED_FILE: &str = "fleet-displaced.json";

fn coded(code: &'static str, msg: impl Into<String>) -> LoginErr {
    LoginErr::Coded {
        code,
        msg: msg.into(),
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `fleetResets` and `displacedState`.
#[derive(Default)]
pub(crate) struct FleetState {
    /// One attempt at a time.
    running: AtomicBool,
    /// The device code whose reset finished, and its account: a repeated request gets the same answer.
    done: Mutex<Option<([u8; 32], String)>>,
    displaced: Mutex<Displaced>,
    /// `afterFleetResetSync` (tests): where a record the sync brought in has just arrived.
    #[cfg(test)]
    pub(crate) after_sync: Mutex<Option<super::Hook>>,
}

impl FleetState {
    pub(crate) fn load(home: &goat2_pen_store::Home) -> Self {
        let s = FleetState::default();
        if let Ok(Some(v)) = home.read_json(DISPLACED_FILE)
            && let Some(r) = DisplacedRecord::from_value(&v)
        {
            lock(&s.displaced).rec = Some(r);
        }
        s
    }
}

#[cfg(test)]
impl FleetState {
    pub(crate) fn has_notice(&self) -> bool {
        lock(&self.displaced).rec.is_some()
    }
}

/// `fleetDisplacedRecord`: what the status shows, with what it is about: a machine that moved to another account or mesh
/// since is not shown it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DisplacedRecord {
    account_id: String,
    mesh_id: String,
    shown: FleetDisplaced,
}

impl DisplacedRecord {
    fn from_value(v: &Value) -> Option<Self> {
        let f = Fields::of(
            v,
            &["accountId", "meshId", "displacedAtMs", "actorNodeName"],
        )
        .ok()?;
        let r = DisplacedRecord {
            account_id: f.string("accountId").ok()?,
            mesh_id: f.string("meshId").ok()?,
            shown: FleetDisplaced {
                displaced_at_ms: f.i64("displacedAtMs").ok()?,
                actor_node_name: f.string("actorNodeName").ok()?,
            },
        };
        (!r.account_id.is_empty()).then_some(r)
    }
    fn to_value(&self) -> Value {
        Value::map(vec![
            ("accountId".into(), Value::str(&self.account_id)),
            ("meshId".into(), Value::str(&self.mesh_id)),
            (
                "displacedAtMs".into(),
                Value::int(self.shown.displaced_at_ms),
            ),
            (
                "actorNodeName".into(),
                Value::str(&self.shown.actor_node_name),
            ),
        ])
    }
}

/// The record in memory. `epoch` moves on whenever a sign-in or sign-out settles it, so the answer to a refresh sent
/// before then changes nothing.
#[derive(Default)]
struct Displaced {
    epoch: u64,
    rec: Option<DisplacedRecord>,
}

/// What a refresh of the entitlement was sent under ([`Account::refresh_mark`]).
pub(crate) struct RefreshMark {
    epoch: u64,
    acct_gen: u64,
    mesh_id: String,
}

/// Op `account.fleet.reset.complete`.
#[derive(Clone)]
pub struct FleetResetRequest {
    pub provider: String,
    pub login_url: String,
    pub start: Start,
    pub confirm_phrase: String,
    pub recovery_code: Secret,
}

impl std::fmt::Debug for FleetResetRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FleetResetRequest").finish_non_exhaustive()
    }
}

/// One attempt's copy of the sign-in the join controller keeps for a reset, and the join generation that owns it.
struct Attempt {
    join_gen: u64,
    tok: TokenCopy,
    prov: String,
    login_url: String,
    /// The service already made this mesh the account's.
    accepted: bool,
}

impl Attempt {
    fn claims(&self) -> Result<&AssertionBody, LoginErr> {
        self.tok
            .0
            .assertion
            .as_ref()
            .map(|a| &a.claims)
            .ok_or_else(used_up)
    }
}

fn used_up() -> LoginErr {
    coded(
        SIGN_IN,
        "this sign-in is used up; start the fleet reset again",
    )
}

/// Clears the mark of the one running attempt.
struct Running<'a>(&'a AtomicBool);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// `sameAccount`: whether binding `b` is absent or of the account `a` names.
fn same_account(b: Option<&MeshAccount>, a: &AssertionBody) -> bool {
    let Some(b) = b else {
        return true;
    };
    if !b.account_id.is_empty() {
        return b.account_id == a.account_id;
    }
    let prov = |p: &str| if p.is_empty() { PROVIDER_GOOGLE } else { p }.to_owned();
    b.sub == a.sub && prov(&b.provider) == prov(&a.provider)
}

impl Account {
    /// Whether a fleet reset runs: this machine may not leave its mesh meanwhile.
    pub(crate) fn fleet_reset_running(&self) -> bool {
        self.joiner.fleet.running.load(Ordering::SeqCst)
    }

    /// `FleetResetComplete`: finishes a sign-in started with [`INTENT_FLEET_RESET`] and makes this machine's mesh the
    /// account's.
    ///
    /// The order is what keeps it safe. The attempt owns a join generation, so a sign-out, a deletion or a newer sign-in
    /// ends it. The outgoing-join mark keeps this mesh from being replaced or bound meanwhile. The sync with every member
    /// comes before the checks, because it can bring the very record that makes them fail, and the checks come right
    /// before the service is asked.
    pub async fn fleet_reset_complete(
        &self,
        ctx: &Cancel,
        req: FleetResetRequest,
    ) -> Result<AccountLoginResult, LoginErr> {
        if req.confirm_phrase.trim() != FLEET_RESET_CONFIRM_PHRASE {
            return Err(coded(
                BLOCKED,
                format!(
                    "type {} to replace the account's fleet",
                    go_quote(FLEET_RESET_CONFIRM_PHRASE.as_bytes())
                ),
            ));
        }
        self.check_not_deleting_or_forgotten(ctx)?;
        let code = Secret::from(req.start.device_code.trim());
        if code.is_empty() {
            return Err(LoginErr::Other(
                "deviceCode is required to complete the fleet reset".into(),
            ));
        }
        let key = login_start_key(&code);
        if let Some(res) = self.finished_fleet_reset(&key) {
            return Ok(res);
        }
        // Nothing is marked while the person has yet to confirm: a page they closed must not hold up another start.
        self.await_fleet_reset(ctx, &req, &code, key).await?;
        if self.joiner.fleet.running.swap(true, Ordering::SeqCst) {
            return Err(coded(
                BLOCKED,
                "a fleet reset is already running on this machine",
            ));
        }
        let _running = Running(&self.joiner.fleet.running);
        // Op leave marks itself before it looks at running, so one of the two always sees the other.
        if self
            .hooks
            .membership()
            .is_some_and(|m| m.leaving.load(Ordering::SeqCst))
        {
            return Err(coded(
                BLOCKED,
                "this machine is leaving its mesh; nothing was changed",
            ));
        }
        // Read under the mark: a request for the same code may have finished the reset meanwhile.
        if let Some(res) = self.finished_fleet_reset(&key) {
            return Ok(res);
        }
        let mut held = self.held_fleet_reset(&key).ok_or_else(used_up)?;
        let ctx = ctx.child();
        if !self.own_account_join(held.join_gen, ctx.clone()) {
            return Err(LoginErr::Forgotten);
        }
        let end = self.reset_barrier(&ctx).await?;
        let synced = async {
            let r = self.require_v11("the account's fleet changes").await;
            r.map_err(|e| coded(BLOCKED, e))
        };
        under(&ctx, synced)
            .await
            .map_err(|e| coded(BLOCKED, e.to_string()))?;
        #[cfg(test)]
        {
            let hook = lock(&self.joiner.fleet.after_sync).clone();
            if let Some(h) = hook {
                h();
            }
        }
        let mesh_id = self.check_fleet_reset(&ctx, &held)?;
        self.ask_fleet_reset(&ctx, &mut held, &mesh_id, req.recovery_code.trim())
            .await?;
        self.bind_fleet_reset(&held, &mesh_id).await?;
        drop(end); // the mesh is bound; the rest waits on nobody's admission
        self.apply_fleet_reset(&ctx, &held, &mesh_id, key)
    }

    /// The outgoing-join mark, with the admissions under way drained, as an account join takes it.
    async fn reset_barrier(&self, ctx: &Cancel) -> Result<OutgoingJoin<'_>, LoginErr> {
        let Some(m) = self.hooks.membership() else {
            return Err(coded(BLOCKED, "this node has no membership lane"));
        };
        let end = m
            .begin_outgoing_join(Some(ctx))
            .await
            .map_err(|e| coded(BLOCKED, e))?;
        if !m.drains_account_admissions() {
            self.drain_account_admissions(Some(ctx))
                .await
                .map_err(|_| LoginErr::Canceled)?;
        }
        Ok(end)
    }

    /// `finishedFleetReset`: answers a repeated request whose reset finished here, while this mesh is still bound to that
    /// account.
    fn finished_fleet_reset(&self, key: &[u8; 32]) -> Option<AccountLoginResult> {
        let account = lock(&self.joiner.fleet.done)
            .as_ref()
            .filter(|(k, _)| k == key)
            .map(|(_, a)| a.clone())?;
        let st = self.status_view().ok()?;
        if account.is_empty() || !st.signed_in || !st.bound || st.account_id != account {
            return None;
        }
        self.reset_answer(&st.provider.clone(), &st.login_url.clone())
            .ok()
    }

    fn reset_answer(&self, prov: &str, login_url: &str) -> Result<AccountLoginResult, LoginErr> {
        let mut res = AccountLoginResult {
            provider: prov.to_owned(),
            login_url: login_url.to_owned(),
            intent: INTENT_FLEET_RESET.into(),
            ..AccountLoginResult::default()
        };
        self.fill_status(&mut res, true)?;
        Ok(res)
    }

    /// `awaitFleetReset`: runs [`Account::redeem_fleet_reset`] for as long as one request may wait. The poll goes on after
    /// that, so a confirmation that comes in between two requests is not lost.
    async fn await_fleet_reset(
        &self,
        ctx: &Cancel,
        req: &FleetResetRequest,
        code: &Secret,
        key: [u8; 32],
    ) -> Result<(), LoginErr> {
        let Some(me) = self.joiner.me() else {
            return self.redeem_fleet_reset(ctx, req, code, key).await;
        };
        let (poll, req, code) = (ctx.clone(), req.clone(), code.clone());
        let redeem =
            tokio::spawn(async move { me.redeem_fleet_reset(&poll, &req, &code, key).await });
        tokio::select! {
            r = redeem => r.unwrap_or_else(|e| Err(LoginErr::Other(e.to_string()))),
            () = ctx.cancelled() => Err(LoginErr::Canceled),
            () = tokio::time::sleep(self.joiner.opts.fleet_reset_confirm()) => Err(coded(
                WAITING,
                "the sign-in is not confirmed on the login page yet, so nothing was changed; ask again to keep waiting",
            )),
        }
    }

    /// `redeemFleetReset`: the sign-in of the reset, redeemed once and then kept by the join controller until its
    /// assertion expires, so a refusal that asks for a recovery code can be answered without signing in again.
    async fn redeem_fleet_reset(
        &self,
        ctx: &Cancel,
        req: &FleetResetRequest,
        code: &Secret,
        key: [u8; 32],
    ) -> Result<(), LoginErr> {
        if self.held_fleet_reset(&key).is_some() {
            return Ok(());
        }
        match self.joiner.flights.started_reset(&key) {
            None => return Err(LoginErr::Forgotten), // not started here, or ended by a sign-out
            Some(true) => {}
            Some(false) => {
                return Err(ClientError::FleetReset(FleetResetError {
                    code: fleet_reset_code::INTENT_REQUIRED,
                })
                .into());
            }
        }
        let saved = self.status_view()?.login_url;
        let login_url = self.login_url_for(&req.login_url, &saved)?;
        let mut prov = req.provider.trim().to_lowercase();
        if prov.is_empty() {
            prov = PROVIDER_GOOGLE.into();
        }
        let mut st = req.start.clone();
        st.device_code = code.clone();
        st.interval = st.interval.max(1);
        if st.expires_in <= 0 {
            st.expires_in = 600;
        }
        let deadline =
            Instant::now() + std::time::Duration::from_secs(st.expires_in.unsigned_abs());
        let now = || self.now_ms();
        let fill = |_: &mut AccountLoginResult| Ok(());
        let started = self.join_ctl().join_gen;
        let (_, err) = self
            .joiner
            .flights
            .complete_device_once(
                ctx,
                device_login_key(&login_url, &prov, code),
                key,
                AccountLoginResult::default(),
                deadline,
                &now,
                &fill,
                |flight| {
                    let (st, prov, login_url) = (st.clone(), prov.clone(), login_url.clone());
                    async move {
                        let held = (key, started);
                        self.redeem_reset_code(&flight, &st, &prov, &login_url, deadline, held)
                            .await
                    }
                },
            )
            .await;
        if let Some(e) = err {
            if e.is(Sentinel::Expired) && self.reset_pending_here() {
                return Err(coded(
                    BIND_PENDING,
                    "the account's fleet is this one already, but this machine is not signed in to it yet; start the reset again to finish",
                ));
            }
            return Err(e);
        }
        Ok(())
    }

    async fn redeem_reset_code(
        &self,
        ctx: &Cancel,
        st: &Start,
        prov: &str,
        login_url: &str,
        deadline: Instant,
        (key, started): ([u8; 32], u64),
    ) -> Redeemed {
        let none = AccountLoginResult::default();
        let waited = under(ctx, self.joiner.seams.wait(self, login_url, st, deadline)).await;
        let tok = match waited {
            Ok(t) => TokenCopy(t),
            Err(e) => return (none, false, Some(e)),
        };
        // Under acct_save a sign-out has either ended this flight or not begun: it does both steps in one hold.
        let _save = self.acct_save();
        if let Err(e) = self.check_not_deleting_or_forgotten(ctx) {
            return (none, true, Some(e));
        }
        // The person went on with something newer while the poll ran, so confirming the old page now ends none of that.
        if !self.acct_join_gen_current(started) {
            let e = coded(
                SIGN_IN,
                "another sign-in or join on this machine came after this one; start the fleet reset again",
            );
            return (none, true, Some(e));
        }
        let join_gen = self.cancel_account_join_non_blocking(true);
        self.hold_sign_in(join_gen, &tok.0, prov, login_url, Some(key));
        (none, true, None)
    }

    /// `heldFleetReset`: a copy of the sign-in kept for the reset of device code `key`.
    fn held_fleet_reset(&self, key: &[u8; 32]) -> Option<Attempt> {
        let j = self.join_ctl();
        let h = j.held.as_ref().filter(|h| h.reset.as_ref() == Some(key))?;
        Some(Attempt {
            join_gen: j.join_gen,
            tok: TokenCopy(h.tok.0.clone()),
            prov: h.prov.clone(),
            login_url: h.login_url.clone(),
            accepted: h.accepted,
        })
    }

    /// `dropFleetReset`: ends the kept sign-in of generation `join_gen`.
    fn drop_fleet_reset(&self, join_gen: u64) {
        let mut j = self.join_ctl();
        if j.join_gen == join_gen && j.held.as_ref().is_some_and(|h| h.reset.is_some()) {
            j.held = None;
        }
    }

    /// `checkFleetReset`: every reason this machine could not bind its mesh to the account right after the service changed
    /// it.
    fn check_fleet_reset(&self, ctx: &Cancel, held: &Attempt) -> Result<String, LoginErr> {
        self.check_join_not_aborted(ctx, held.join_gen)?;
        // A node that keeps no account records would fail closed at the binding, after the old fleet lost the account.
        if !self.core.honours_accounts() {
            return Err(coded(
                BLOCKED,
                "this node cannot be bound to an account; nothing was changed",
            ));
        }
        if held.claims()?.account_id.is_empty() {
            self.drop_fleet_reset(held.join_gen);
            return Err(coded(
                BLOCKED,
                "the login service did not say which account this is; nothing was changed",
            ));
        }
        let v = self.mesh_store().view();
        if v.mesh_id.is_empty() || !v.members.contains_key(&self.id.sign_pub_b64()) {
            return Err(coded(
                BLOCKED,
                "this machine is not a member of its own mesh any more, so it cannot become the account's fleet",
            ));
        }
        if !same_account(v.account.as_ref(), held.claims()?) {
            return Err(coded(
                BLOCKED,
                "this machine's fleet is bound to another account; nothing was changed",
            ));
        }
        Ok(v.mesh_id.clone())
    }

    /// `askFleetReset`: makes `mesh_id` the account's fleet at the service, unless it is already. Afterwards `held`
    /// carries the entitlement the service gave, and the kept sign-in only binds from then on.
    async fn ask_fleet_reset(
        &self,
        ctx: &Cancel,
        held: &mut Attempt,
        mesh_id: &str,
        recovery_code: &str,
    ) -> Result<(), LoginErr> {
        if held.accepted {
            return Ok(());
        }
        let account_id = held.claims()?.account_id.clone();
        let old = held.tok.target().to_owned();
        let me = self.id.node_id();
        let mut entitlement = Secret::default();
        if old == mesh_id {
            // An earlier reset did this already and its answer was lost, or the fleet was never another one. The reset
            // itself registers the machine it runs on; a reset sign-in may not register one, so a machine the service does
            // not list needs an ordinary sign-in, which binds here because the meshes agree.
            let listed = held.tok.members();
            if !listed.iter().any(|m| m.is_host() && m.node_id == me) {
                self.drop_fleet_reset(held.join_gen);
                return Err(ClientError::FleetReset(FleetResetError {
                    code: fleet_reset_code::APPLIED,
                })
                .into());
            }
            match self
                .refresh_account_entitlement(ctx, &held.login_url, &account_id)
                .await
            {
                Ok(r) => entitlement = r.entitlement,
                Err(e) => self.core.log(&format!(
                    "fleet reset: the entitlement follows with the next refresh: {e}"
                )),
            }
        } else {
            let name = self.joiner.seams.node_name(self);
            let a = held.tok.0.assertion.as_ref().ok_or_else(used_up)?;
            let asked = self.joiner.seams.fleet_reset(
                self,
                &held.login_url,
                a,
                &old,
                mesh_id,
                &name,
                recovery_code,
            );
            match under(ctx, asked).await {
                Ok(r) => {
                    self.core.log(&format!(
                        "the account's fleet is now mesh {mesh_id}; {} machine(s) of the old one lost the account",
                        r.displaced_count
                    ));
                    entitlement = r.entitlement;
                }
                Err(e) => return Err(self.fleet_reset_failed(held.join_gen, e)),
            }
        }
        // A sign-out or deletion that came while the service answered wins: nothing of the reset is written, and the next
        // sign-in here binds, since the account's mesh is this one.
        let _save = self.acct_save();
        self.check_join_not_aborted(ctx, held.join_gen)?;
        if !entitlement.is_empty() {
            held.tok.0.entitlement = entitlement;
        }
        {
            let mut j = self.join_ctl();
            if j.join_gen == held.join_gen
                && let Some(h) = j.held.as_mut().filter(|h| h.reset.is_some())
            {
                h.accepted = true;
                h.tok.0.entitlement = held.tok.0.entitlement.clone();
            }
        }
        let pending = Value::map(vec![
            ("accountId".into(), Value::str(&account_id)),
            ("meshId".into(), Value::str(mesh_id)),
        ]);
        if let Err(e) = self.core.home().write_json(PENDING_FILE, &pending, 0o600) {
            self.core.log(&format!("{PENDING_FILE}: {e}"));
        }
        Ok(())
    }

    /// `fleetResetFailed`: keeps the sign-in after a refusal another try can answer, and drops it otherwise.
    fn fleet_reset_failed(&self, join_gen: u64, e: LoginErr) -> LoginErr {
        use fleet_reset_code::*;
        match &e {
            LoginErr::Client(ClientError::FleetReset(r)) => {
                let again = [
                    RECOVERY_CODE_REQUIRED,
                    INVALID_RECOVERY_CODE,
                    RATE_LIMITED,
                    CODE_RATE_LIMITED,
                ];
                if !again.contains(&r.code) {
                    self.drop_fleet_reset(join_gen);
                }
                e
            }
            LoginErr::Client(ClientError::Http(h)) if h.status < 500 => {
                self.drop_fleet_reset(join_gen);
                e
            }
            // No answer, a broken one or a server error: the reset may have happened. Only a new reset sign-in is safe: it
            // binds when the account's mesh is this one and resets when it is not, while an ordinary one could join the
            // old fleet.
            _ => {
                self.drop_fleet_reset(join_gen);
                coded(
                    ANSWER_LOST,
                    format!(
                        "the login service's answer was lost, so the fleet may have changed already; start the reset again to finish: {e}"
                    ),
                )
            }
        }
    }

    /// `bindFleetReset`: signs the binding of `mesh_id`, if the attempt's generation still stands and the mesh allows it
    /// at that moment.
    async fn bind_fleet_reset(&self, held: &Attempt, mesh_id: &str) -> Result<(), LoginErr> {
        let tok = &held.tok.0;
        let claims = held.claims()?;
        let acct = MeshAccount {
            login_url: held.login_url.clone(),
            login_key: tok.login_key.mesh_key(),
            sub: tok.account.sub.clone(),
            account_id: tok.account.account_id.clone(),
            provider: held.prov.clone(),
        };
        self.claim_next_lineage(&tok.account.sub, mesh_id)
            .map_err(|e| coded(BIND_PENDING, e.to_string()))?;
        let _admit = match self.hooks.membership() {
            Some(m) => Some(m.admit.lock().await),
            None => None,
        };
        let _save = self.acct_save();
        self.check_join_not_aborted(&Cancel::new(), held.join_gen)?;
        let s = self.mesh_store();
        if s.mesh_id() != mesh_id {
            return Err(coded(
                BIND_PENDING,
                "this machine's mesh changed while the account's fleet was reset; start the reset again",
            ));
        }
        if s.view().account.as_ref() == Some(&acct) {
            return Ok(());
        }
        let fields = RecordFields {
            bind: Some(acct),
            ..RecordFields::default()
        };
        s.append_as_member(&self.id, TYPE_ACCOUNT, self.now_ms(), &fields, &mut |v| {
            if same_account(v.account.as_ref(), claims) {
                Ok(())
            } else {
                Err("this machine's fleet was bound to another account meanwhile".into())
            }
        })
        .map(drop)
        .map_err(|e: StoreError| {
            coded(
                BIND_PENDING,
                format!(
                    "the account's fleet is this one now, but binding it here failed; try again: {e}"
                ),
            )
        })
    }

    /// `applyFleetReset`: signs this machine in to the account its mesh is bound to now.
    fn apply_fleet_reset(
        &self,
        ctx: &Cancel,
        held: &Attempt,
        mesh_id: &str,
        key: [u8; 32],
    ) -> Result<AccountLoginResult, LoginErr> {
        let tok = &held.tok.0;
        let local = build_local_account_state(tok, &held.prov, &held.login_url);
        self.set_local_account_state_if_join_gen(ctx, &local, held.join_gen)?;
        self.clear_fleet_displaced();
        self.remove_fleet_reset_pending();
        self.drop_fleet_reset(held.join_gen);
        *lock(&self.joiner.fleet.done) = Some((key, local.account_id.clone()));
        let meta = Value::map(vec![
            ("loginUrl".into(), Value::str(&held.login_url)),
            ("sub".into(), Value::str(&tok.account.sub)),
            ("email".into(), Value::str(&tok.account.email)),
            ("meshId".into(), Value::str(mesh_id)),
        ]);
        let _ = self.core.home().write_json(LOGIN_FILE, &meta, 0o600);
        self.set_account_join_status_for_gen(
            held.join_gen,
            Some(AccountMeshJoinStatus {
                member_count: count(self.core.view().members.len()),
                ..join_status("bound", mesh_id, "", &self.id.fingerprint())
            }),
        );
        self.joiner.seams.poke_entitlement_refresh(self);
        if let Some(me) = self.joiner.me() {
            tokio::spawn(async move { me.joiner.seams.push_all(&me).await });
        }
        self.reset_answer(&held.prov, &held.login_url)
    }

    /// Whether the service made this mesh the account's and binding it is still to come.
    fn reset_pending_here(&self) -> bool {
        let Ok(Some(v)) = self.core.home().read_json(PENDING_FILE) else {
            return false;
        };
        let mesh = Fields::of(&v, &["accountId", "meshId"]).and_then(|f| f.string("meshId"));
        mesh.is_ok_and(|m| !m.is_empty() && m == self.core.view().mesh_id)
    }

    pub(crate) fn remove_fleet_reset_pending(&self) {
        self.remove_state_file(PENDING_FILE);
    }

    fn remove_state_file(&self, name: &str) {
        if let Err(e) = self.core.home().remove(name) {
            self.core.log(&format!("{name}: {e}"));
        }
    }

    /// `dropFleetResetForSwap`: ends a reset's sign-in when another mesh replaces the one the person confirmed. The caller
    /// holds `acct_save`.
    pub(crate) fn drop_fleet_reset_for_swap(&self) {
        let reset = self
            .join_ctl()
            .held
            .as_ref()
            .is_some_and(|h| h.reset.is_some());
        if reset {
            self.cancel_account_join_non_blocking(true);
        }
        self.remove_fleet_reset_pending();
    }

    /// `clearFleetDisplaced`.
    pub(crate) fn clear_fleet_displaced(&self) {
        let mut d = lock(&self.joiner.fleet.displaced);
        d.epoch += 1;
        if d.rec.take().is_some() {
            self.remove_state_file(DISPLACED_FILE);
        }
    }

    /// `fleetDisplaced`: what the account status shows for `account_id` on mesh `mesh_id`.
    pub(crate) fn fleet_displaced(
        &self,
        account_id: &str,
        mesh_id: &str,
    ) -> Option<FleetDisplaced> {
        lock(&self.joiner.fleet.displaced)
            .rec
            .as_ref()
            .filter(|r| {
                !account_id.is_empty() && r.account_id == account_id && r.mesh_id == mesh_id
            })
            .map(|r| r.shown.clone())
    }

    /// Read before an entitlement refresh is sent, for [`Account::note_refresh`].
    pub(crate) fn refresh_mark(&self) -> RefreshMark {
        RefreshMark {
            epoch: lock(&self.joiner.fleet.displaced).epoch,
            acct_gen: self.shared.acct_gen.load(Ordering::SeqCst),
            mesh_id: self.core.view().mesh_id.clone(),
        }
    }

    /// The second half of `refreshAccountEntitlement`, for every refresh of this node: its answer also says whether this
    /// machine was displaced. `err` is the refresh's error.
    pub(crate) fn note_refresh(
        &self,
        mark: &RefreshMark,
        account_id: &str,
        err: Option<&ClientError>,
    ) {
        let gone: Option<&DisplacedError> = match err {
            None => None,
            Some(ClientError::Displaced(g)) => Some(g),
            Some(_) => return,
        };
        let mut d = lock(&self.joiner.fleet.displaced);
        if d.epoch != mark.epoch || self.shared.acct_gen.load(Ordering::SeqCst) != mark.acct_gen {
            return;
        }
        let Some(gone) = gone else {
            if d.rec.take().is_some() {
                self.remove_state_file(DISPLACED_FILE);
            }
            return;
        };
        let rec = DisplacedRecord {
            account_id: account_id.to_owned(),
            mesh_id: mark.mesh_id.clone(),
            shown: FleetDisplaced {
                displaced_at_ms: gone.displaced_at_ms,
                actor_node_name: gone.actor_node_name.clone(),
            },
        };
        if d.rec.as_ref() == Some(&rec) {
            return;
        }
        if let Err(e) = self
            .core
            .home()
            .write_json(DISPLACED_FILE, &rec.to_value(), 0o600)
        {
            self.core.log(&format!("{DISPLACED_FILE}: {e}"));
        }
        d.rec = Some(rec);
    }

    /// `refreshAccountEntitlement` through this part's seams.
    pub(crate) async fn refresh_account_entitlement(
        &self,
        ctx: &Cancel,
        login_url: &str,
        account_id: &str,
    ) -> Result<crate::account::client::EntitlementRefreshResult, LoginErr> {
        let mark = self.refresh_mark();
        let seams = Arc::clone(&self.joiner.seams);
        let r = under(ctx, seams.refresh_entitlement(self, login_url, account_id)).await;
        match &r {
            Ok(_) => self.note_refresh(&mark, account_id, None),
            Err(LoginErr::Client(c)) => self.note_refresh(&mark, account_id, Some(c)),
            Err(_) => {}
        }
        r
    }
}
