//! Every call this part makes into another part of the account lane, or into a lane beside it, goes through one method
//! of [`Seams`]. Each method is named after the Go function it stands for, with the Go signature in its doc comment.
//! The default bodies are the production calls: part `local` (account state, entitlement, deletion hold, delete intent,
//! markers, push revocation, status) and its login service client, part `admission` (the kind 0x04 joiner side,
//! binding, pending and forget books, the account desk), part `codes` (live invites, code joins) and the lanes beside
//! this one. Unit tests replace some of them with doubles ([`super::Options::seams`]); production uses [`Lanes`], which
//! overrides nothing.
//!
//! Ports to other lanes (integrator hand-offs, listed in the P2-G devlog): [`Seams::replace_mesh`] and
//! [`Seams::cancel_all_live_invites`] go through part `codes`' membership port (P2-B's `MembershipPort` /
//! `BoundBook`); [`Seams::revoke_all_service_clients_with_ids`] and [`Seams::clear_service_invites`] call P2-E's
//! services. Each answers as Go does with that lane's state empty when the lane is absent.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::control::answers::AccountStatus;
use goat2_pen_proto::login::Assertion;
use goat2_pen_proto::mesh::record::Account as MeshAccount;
use goat2_pen_store::forgets::PendingForget;
use goat2_pen_store::mesh_file::MeshFile;
use zeroize::Zeroizing;

use crate::account::Account;
use crate::account::admission::{AccountOutcome, PendingStatus};
use crate::account::client::{
    Client, ClientError, Ctx, CtxError, EntitlementRefreshResult, FleetResetResult, RegisterResult,
    Sentinel, Start, Token, VouchResult,
};
use crate::account::local::{
    DeleteIntent, LocalAccountState, SetStateError, push_revoke_context, resolve_login_url,
    valid_push_gateway_url,
};
use crate::membership::{JoinError, MeshLink};

/// The errors of the flows here: the login service client's (each with Go's text), the flights' own, and any other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginErr {
    /// A login service client error (its sentinels, `*ConflictError`, `*HTTPError`, `*DeviceLimitError`,
    /// `*VouchError`, transport errors).
    Client(ClientError),
    /// `errLoginFlightForgotten` (login_flight.go:48).
    Forgotten,
    /// `context.Canceled`.
    Canceled,
    /// `context.DeadlineExceeded`.
    DeadlineExceeded,
    /// `*codedError`: an error with a code a program can act on beside the text for a person.
    Coded { code: &'static str, msg: String },
    /// Any other error, with its text.
    Other(String),
}

impl LoginErr {
    /// The client's sentinel `s` as an error.
    pub fn sentinel(s: Sentinel) -> Self {
        LoginErr::Client(ClientError::Sentinel(s))
    }

    /// `login.ErrAccountDeleting`.
    pub fn account_deleting() -> Self {
        Self::sentinel(Sentinel::AccountDeleting)
    }

    /// `errors.Is(err, s)` for a client sentinel, through a conflict's wrapped sentinel.
    pub fn is(&self, s: Sentinel) -> bool {
        matches!(self, LoginErr::Client(c) if c.is(s))
    }

    /// `errorCode`: the code this error goes out with, "" for none.
    pub fn code(&self) -> &'static str {
        match self {
            LoginErr::Coded { code, .. } => code,
            LoginErr::Client(ClientError::FleetReset(r)) => r.code,
            _ => "",
        }
    }

    /// `errors.As(err, &*ConflictError)`.
    pub fn is_conflict(&self) -> bool {
        matches!(self, LoginErr::Client(ClientError::Conflict(_)))
    }

    /// A context error (Canceled or DeadlineExceeded), also inside a transport error (Go's `*url.Error` unwraps to it).
    pub fn is_context(&self) -> bool {
        match self {
            LoginErr::Canceled | LoginErr::DeadlineExceeded => true,
            LoginErr::Client(ClientError::Transport { err, .. }) => {
                err == "context canceled" || err == "context deadline exceeded"
            }
            _ => false,
        }
    }
}

impl fmt::Display for LoginErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoginErr::Client(e) => e.fmt(f),
            LoginErr::Forgotten => f.write_str(super::flights::FORGOTTEN),
            LoginErr::Canceled => f.write_str("context canceled"),
            LoginErr::DeadlineExceeded => f.write_str("context deadline exceeded"),
            LoginErr::Coded { msg, .. } => f.write_str(msg),
            LoginErr::Other(s) => f.write_str(s),
        }
    }
}

impl From<String> for LoginErr {
    fn from(s: String) -> Self {
        LoginErr::Other(s)
    }
}

impl From<ClientError> for LoginErr {
    fn from(e: ClientError) -> Self {
        match e {
            ClientError::Ctx(CtxError::Canceled) => LoginErr::Canceled,
            ClientError::Ctx(CtxError::DeadlineExceeded) => LoginErr::DeadlineExceeded,
            e => LoginErr::Client(e),
        }
    }
}

impl From<SetStateError> for LoginErr {
    fn from(e: SetStateError) -> Self {
        match e {
            SetStateError::FlightForgotten => LoginErr::Forgotten,
            SetStateError::AccountDeleting => LoginErr::account_deleting(),
            SetStateError::Guard(s) => LoginErr::Other(s),
        }
    }
}

/// A guard `setLocalAccountStateGuarded` runs under `acctSave` before it writes.
pub type StateGuard<'a> = &'a (dyn Fn() -> Result<(), LoginErr> + Send + Sync);

/// What `revokeAllServiceClientsWithIDs` answers: the clients revoked, the sessions closed and the client ids.
pub type Revoked = (usize, usize, Vec<String>);

/// `d.now()` as a wall clock time.
fn now(acct: &Account) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(acct.core.now_ms()).unwrap_or(0))
}

/// `login.New(loginURL)`.
fn client(login_url: &str) -> Client {
    Client::new(login_url)
}

/// Keeps the first `LoginErr` a callback returned, so it comes back as it was through a `String` error path.
#[derive(Default)]
struct Kept(Mutex<Option<LoginErr>>);

impl Kept {
    fn keep(&self, e: LoginErr) -> String {
        let text = e.to_string();
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_or_insert(e);
        text
    }

    fn take(&self) -> Option<LoginErr> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).take()
    }
}

/// `setLocalAccountState(Guarded)(ctx, st, guard)` on part `local`: `ctx` is read live under `acct_save` (Go's
/// `ctx.Err() != nil` there), so a cancellation while the write waits for the lock refuses it; a guard's error comes
/// back as the guard returned it.
pub(crate) fn set_local_state(
    acct: &Account,
    ctx: &Cancel,
    st: &LocalAccountState,
    guard: Option<StateGuard<'_>>,
) -> Result<(), LoginErr> {
    let ended = || ctx.is_cancelled();
    let kept = Kept::default();
    let res = match guard {
        Some(g) => {
            let f = || g().map_err(|e| kept.keep(e));
            acct.set_local_account_state_checked(&ended, Some(st.clone()), Some(&f))
        }
        None => acct.set_local_account_state_checked(&ended, Some(st.clone()), None),
    };
    res.map_err(|e| kept.take().unwrap_or_else(|| e.into()))
}

/// What this part needs from the parts and lanes beside it. See the module docs.
pub trait Seams: Send + Sync {
    // ---- part local (account.go, entitlement_refresh.go, login/client.go) ----

    /// `func (d *Daemon) AccountStatus() AccountStatus` (account.go).
    fn account_status(&self, acct: &Account) -> AccountStatus {
        acct.account_status()
    }

    /// `func resolveLoginURL(override, saved string) string` (account.go:1447-1459).
    fn resolve_login_url(&self, acct: &Account, over: &str, saved: &str) -> String {
        resolve_login_url(acct.core.channel(), over, saved)
    }

    /// `func validPushGatewayURL(raw string) (string, error)`; `Err` carries Go's error text.
    fn valid_push_gateway_url(&self, _acct: &Account, raw: &str) -> Result<String, String> {
        valid_push_gateway_url(raw)
    }

    /// `func (d *Daemon) nodeName() string`.
    fn node_name(&self, acct: &Account) -> String {
        acct.node_name()
    }

    /// `func (c *Client) StartWithIntent(ctx, id, name, provider, intent string) (Start, error)`.
    fn start_with_intent<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        name: &'a str,
        provider: &'a str,
        intent: &'a str,
    ) -> BoxFuture<'a, Result<Start, LoginErr>> {
        Box::pin(async move {
            client(login_url)
                .start_with_intent(&Ctx::background(), Some(&acct.id), name, provider, intent)
                .await
                .map_err(LoginErr::from)
        })
    }

    /// `func (c *Client) Wait(ctx, id, s Start) (*Token, error)` with `ctx`'s deadline `deadline`: no poll leaves after
    /// it, but a poll already out is still read (`pollOnce`, #4131). The caller cancels it by dropping the future.
    fn wait<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        st: &'a Start,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'a, Result<Token, LoginErr>> {
        Box::pin(async move {
            let ctx = Ctx::background().with_deadline(deadline);
            client(login_url)
                .wait(&ctx, &acct.id, st)
                .await
                .map_err(LoginErr::from)
        })
    }

    /// `func (c *Client) RegisterWithResult(ctx, id, a *Assertion, meshID string) (*RegisterResult, error)`. A token
    /// without an assertion never reaches here (`Wait` verifies it); Go would dereference nil, this answers an error.
    fn register_with_result<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        assertion: Option<&'a Assertion>,
        mesh_id: &'a str,
    ) -> BoxFuture<'a, Result<RegisterResult, LoginErr>> {
        Box::pin(async move {
            let a = assertion
                .ok_or_else(|| LoginErr::Other("login: the sign-in carries no assertion".into()))?;
            client(login_url)
                .register_with_result(&Ctx::background(), &acct.id, a, mesh_id)
                .await
                .map_err(LoginErr::from)
        })
    }

    /// `func (c *Client) RefreshEntitlement(ctx, id, accountID string, now time.Time) (*EntitlementRefreshResult, error)`.
    fn refresh_entitlement<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        account_id: &'a str,
    ) -> BoxFuture<'a, Result<EntitlementRefreshResult, LoginErr>> {
        Box::pin(async move {
            client(login_url)
                .refresh_entitlement(&Ctx::background(), Some(&acct.id), account_id, now(acct))
                .await
                .map_err(LoginErr::from)
        })
    }

    /// `func (c *Client) FleetReset(ctx, id, a *Assertion, oldMeshID, newMeshID, name, recoveryCode string, now time.Time)
    /// (*FleetResetResult, error)`.
    #[allow(clippy::too_many_arguments)] // reason: Go's signature, one argument per request member
    fn fleet_reset<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        assertion: &'a Assertion,
        old_mesh_id: &'a str,
        new_mesh_id: &'a str,
        name: &'a str,
        recovery_code: &'a str,
    ) -> BoxFuture<'a, Result<FleetResetResult, LoginErr>> {
        Box::pin(async move {
            client(login_url)
                .fleet_reset(
                    &Ctx::background(),
                    &acct.id,
                    assertion,
                    old_mesh_id,
                    new_mesh_id,
                    name,
                    recovery_code,
                    now(acct),
                )
                .await
                .map_err(LoginErr::from)
        })
    }

    /// `func (c *Client) DeleteAccount(ctx, id, accountID string, now time.Time) (DeleteAccountResponse, error)`.
    fn delete_account<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        account_id: &'a str,
    ) -> BoxFuture<'a, Result<(), LoginErr>> {
        Box::pin(async move {
            client(login_url)
                .delete_account(&Ctx::background(), Some(&acct.id), account_id, now(acct))
                .await
                .map(|_| ())
                .map_err(LoginErr::from)
        })
    }

    /// `func (c *Client) Vouch(ctx, id, accountID, meshID string, memberSignPub, memberNoisePub []byte, name string,
    /// now time.Time) (*VouchResult, error)`.
    #[allow(clippy::too_many_arguments)] // reason: Go's signature, one argument per request member
    fn vouch<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        account_id: &'a str,
        mesh_id: &'a str,
        sign_pub: [u8; 32],
        noise_pub: [u8; 32],
        name: &'a str,
    ) -> BoxFuture<'a, Result<VouchResult, LoginErr>> {
        Box::pin(async move {
            client(login_url)
                .vouch(
                    &Ctx::background(),
                    Some(&acct.id),
                    account_id,
                    mesh_id,
                    &sign_pub,
                    &noise_pub,
                    name,
                    now(acct),
                )
                .await
                .map_err(LoginErr::from)
        })
    }

    /// `func (d *Daemon) setLocalAccountState(ctx, st *LocalAccountState) error`; `ctx` is checked under `acct_save`.
    fn set_local_account_state(
        &self,
        acct: &Account,
        ctx: &Cancel,
        st: &LocalAccountState,
    ) -> Result<(), LoginErr> {
        set_local_state(acct, ctx, st, None)
    }

    /// `func (d *Daemon) setLocalAccountStateGuarded(ctx, st *LocalAccountState, guard func() error) error`.
    fn set_local_account_state_guarded(
        &self,
        acct: &Account,
        ctx: &Cancel,
        st: &LocalAccountState,
        guard: StateGuard<'_>,
    ) -> Result<(), LoginErr> {
        set_local_state(acct, ctx, st, Some(guard))
    }

    /// `func (d *Daemon) loadDeleteIntent() (*deleteIntent, bool, error)`.
    fn load_delete_intent(&self, acct: &Account) -> Result<Option<DeleteIntent>, String> {
        acct.load_delete_intent()
    }

    /// `func (d *Daemon) saveDeleteIntent(intent deleteIntent) error`.
    fn save_delete_intent(&self, acct: &Account, intent: &DeleteIntent) -> Result<(), String> {
        acct.save_delete_intent(intent)
    }

    /// `func (d *Daemon) removeDeleteIntent() error`.
    fn remove_delete_intent(&self, acct: &Account) -> Result<(), String> {
        acct.remove_delete_intent()
    }

    /// `func (d *Daemon) pokeEntitlementRefresh()`.
    fn poke_entitlement_refresh(&self, acct: &Account) {
        acct.poke_entitlement_refresh();
    }

    /// `func (d *Daemon) entitlementToken() string`.
    fn entitlement_token(&self, acct: &Account) -> Zeroizing<String> {
        Zeroizing::new(acct.entitlement_token())
    }

    /// `d.localAcct` read under `d.mu` (a copy; `None` when signed out).
    fn local_account(&self, acct: &Account) -> Option<LocalAccountState> {
        acct.local.cell.with(|i| i.local_acct.clone())
    }

    /// `d.localAcct.PushDeviceIDs = nil` under `d.mu` (account.go:2200-2204).
    fn clear_push_device_ids(&self, acct: &Account) {
        acct.local.cell.with(|i| {
            if let Some(st) = i.local_acct.as_mut() {
                st.push_device_ids.clear();
            }
        });
    }

    /// Step 5's hold of `d.mu` (account.go:2271-2279): `clearEntitlementCountsLocked`, the cached entitlement zeroed,
    /// the identities and push devices dropped and `d.localAcct = nil`. The caller holds `acctSave`.
    fn clear_local_account_locked(&self, acct: &Account) {
        acct.local.cell.with(|i| {
            i.clear_counts();
            // The state's entitlement bytes are wiped when it drops.
            i.local_acct = None;
        });
    }

    /// `func (d *Daemon) persistLocalAccountState(nil) error` (the caller holds `acctSave`).
    fn persist_local_account_state_none(&self, acct: &Account) -> Result<(), String> {
        acct.persist_local_account_state(None)
    }

    /// `func (d *Daemon) persistEntitlementToken(nil) error` (the caller holds `acctSave`).
    fn persist_entitlement_token_none(&self, acct: &Account) -> Result<(), String> {
        acct.persist_entitlement_token(b"")
    }

    /// `func (d *Daemon) setDeletionHold(on bool) error` (the caller holds the link lifecycle lock, Go's `relaysMu`).
    fn set_deletion_hold(&self, acct: &Account, on: bool) -> Result<(), String> {
        acct.set_deletion_hold(on)
    }

    /// `func (d *Daemon) signedIn() bool`.
    fn signed_in(&self, acct: &Account) -> bool {
        acct.signed_in()
    }

    /// `func (d *Daemon) deletionHolds() bool`.
    fn deletion_holds(&self, acct: &Account) -> bool {
        acct.deletion_holds()
    }

    /// `func (d *Daemon) isSignedOutMarker() bool`.
    fn is_signed_out_marker(&self, acct: &Account) -> bool {
        acct.is_signed_out_marker()
    }

    /// `d.opt.OnPushRevoke != nil`.
    fn push_revoker_configured(&self, acct: &Account) -> bool {
        acct.opts.local.on_push_revoke.is_some()
    }

    /// `d.opt.OnPushRevoke(ctx, accountID, deviceIDs) error`, bounded as the push revocations of a logout are (the
    /// caller ends it with the deletion's context).
    fn on_push_revoke<'a>(
        &'a self,
        acct: &'a Account,
        account_id: &'a str,
        devices: &'a [String],
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            match &acct.opts.local.on_push_revoke {
                Some(r) => {
                    r.call(
                        push_revoke_context(&Ctx::background()),
                        account_id.to_owned(),
                        devices.to_vec(),
                    )
                    .await
                }
                None => Ok(()),
            }
        })
    }

    // ---- part admission (mesh/account.go, account.go, pending.go, forgets.go) ----

    /// `func mesh.AccountJoin(ctx, l Link, id, name string, assertion json.RawMessage) (AccountOutcome, error)`.
    fn mesh_account_join<'a>(
        &'a self,
        acct: &'a Account,
        link: MeshLink,
        name: &'a str,
        assertion: &'a [u8],
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'a, Result<AccountOutcome, JoinError>> {
        Box::pin(super::race::protocol_account_join(
            link,
            &acct.id,
            acct.core.channel(),
            name,
            assertion,
            deadline,
        ))
    }

    /// `func mesh.RefreshAccountQR(ctx, l Link) (AccountOutcome, error)`.
    fn refresh_account_qr<'a>(
        &'a self,
        _acct: &'a Account,
        link: MeshLink,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'a, Result<AccountOutcome, JoinError>> {
        Box::pin(async move {
            crate::account::admission::refresh_account_qr(link.as_ref(), deadline).await
        })
    }

    /// `func mesh.CheckPending(ctx, l Link) (PendingStatus, error)`.
    fn check_pending<'a>(
        &'a self,
        _acct: &'a Account,
        link: MeshLink,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'a, Result<PendingStatus, JoinError>> {
        Box::pin(
            async move { crate::account::admission::check_pending(link.as_ref(), deadline).await },
        )
    }

    /// `func (d *Daemon) bindAccount(ctx, nil) ([]PushResult, error)` (the unbind of an account deletion).
    fn unbind_account<'a>(&'a self, acct: &'a Account) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let me = acct
                .joiner
                .me()
                .ok_or_else(|| "account: the node stopped".to_owned())?;
            me.bind_account(None).await.map(|_| ())
        })
    }

    /// `func (d *Daemon) bindAccountAndApply(ctx, a *mesh.Account, st *LocalAccountState) ([]PushResult, error)`: the
    /// binding, with `setLocalAccountState(ctx, st)` in place of the binding's own sign-in; its error comes back as it
    /// was.
    fn bind_account_and_apply<'a>(
        &'a self,
        acct: &'a Account,
        ctx: &'a Cancel,
        binding: &'a MeshAccount,
        st: &'a LocalAccountState,
    ) -> BoxFuture<'a, Result<(), LoginErr>> {
        Box::pin(async move {
            let me = acct
                .joiner
                .me()
                .ok_or_else(|| LoginErr::Other("account: the node stopped".into()))?;
            let kept = Kept::default();
            let apply = || async { set_local_state(acct, ctx, st, None).map_err(|e| kept.keep(e)) };
            let res = me
                .bind_account_and_apply(Some(binding.clone()), Some(apply))
                .await;
            res.map(|_| ())
                .map_err(|e| kept.take().unwrap_or(LoginErr::Other(e)))
        })
    }

    /// `func (b *pendingBook) clearAll() (int, error)`.
    fn pending_clear_all(&self, acct: &Account) -> Result<usize, String> {
        acct.pending_clear_all()
    }

    /// `func (b *forgetBook) clearAll() (int, error)`.
    fn forgets_clear_all(&self, acct: &Account) -> Result<usize, String> {
        acct.forgets_clear_all()
    }

    /// `func (b *forgetBook) add(list []PendingForget) error`.
    fn forgets_add(&self, acct: &Account, list: Vec<PendingForget>) -> Result<(), String> {
        acct.forgets_add(&list)
    }

    /// `func (d *Daemon) closeAllAccountSessions() int` (account.go:2351-2362: the account desk's slots, closed 4401);
    /// resolves once every close completed.
    fn close_all_account_sessions<'a>(&'a self, acct: &'a Account) -> BoxFuture<'a, usize> {
        Box::pin(acct.close_all_account_sessions())
    }

    // ---- part codes (boundinvite.go, codejoin.go) ----

    /// `func (b *inviteBook) CancelAllLive(now time.Time) (int, error)` through part `codes`' membership port. A node
    /// without the membership lane has no invite book: none is live (Go's answer with an empty book).
    fn cancel_all_live_invites(&self, acct: &Account, now_ms: i64) -> Result<usize, String> {
        if acct.hooks.membership().is_none() {
            return Ok(0);
        }
        acct.cancel_all_live(now_ms)
    }

    /// `func (d *Daemon) hasActiveCodeJoins() bool` (account_join.go:206-211).
    fn has_active_code_joins(&self, acct: &Account) -> bool {
        acct.has_active_code_joins()
    }

    // ---- lanes beside this one ----

    /// `func (d *Daemon) replaceMesh(s *mesh.Store, relays []string, name string) error` (ops.go): P2-B's
    /// `Membership::replace` through part `codes`' membership port (the integrator implements it on P2-B's type).
    /// `since` is the account deletion count the join read with its generation (`Account::deletion_epoch`).
    fn replace_mesh(
        &self,
        acct: &Account,
        store: MeshFile,
        name: &str,
        since: u64,
    ) -> Result<(), String> {
        crate::account::codes::replace_mesh(acct, store, name, since)
    }

    /// `func (d *Daemon) revokeAllServiceClientsWithIDs() (clientsRevoked, sessionsClosed int, clientIDs []string)`
    /// (account.go:2383-2420): lane P2-E's `Services::revoke_all_service_clients_with_ids` (every list and invite
    /// dropped, then every client session and handshake closed through lane P2-H). Without the services lane, Go's
    /// answer with none.
    fn revoke_all_service_clients_with_ids<'a>(
        &'a self,
        acct: &'a Account,
    ) -> BoxFuture<'a, Result<Revoked, String>> {
        Box::pin(async move {
            match acct.hooks.services() {
                Some(s) => Ok(s.revoke_all_service_clients_with_ids().await),
                None => Ok((0, 0, Vec::new())),
            }
        })
    }

    /// `func (d *Daemon) clearServiceInvites() int` (account.go:2364-2376): lane P2-E's
    /// `Services::clear_service_invites`. Without the services lane, none.
    fn clear_service_invites(&self, acct: &Account) -> Result<usize, String> {
        Ok(acct
            .hooks
            .services()
            .map_or(0, |s| s.clear_service_invites()))
    }

    /// `d.svc.hasSoloBlocker(now)` (reach.go): lane P2-E's.
    fn services_solo_blocker(&self, acct: &Account, now_ms: i64) -> bool {
        acct.hooks
            .services()
            .is_some_and(|s| s.has_solo_blocker(now_ms))
    }

    /// `d.inviteBook().AnyLive(now)`: lane P2-B's invite book.
    fn invites_any_live(&self, acct: &Account, now_ms: i64) -> bool {
        acct.hooks
            .membership()
            .is_some_and(|m| m.book().any_live(now_ms))
    }

    /// `d.pushAll(ctx)`: lane P2-B's.
    fn push_all<'a>(&'a self, acct: &'a Account) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Some(m) = acct.hooks.membership() {
                m.push_all().await;
            }
        })
    }
}

/// The production seams (see the module docs).
#[derive(Debug, Default)]
pub struct Lanes;

impl Seams for Lanes {}

/// The seams a part uses: the test's, else [`Lanes`].
pub(crate) fn chosen(s: Option<&Arc<dyn Seams>>) -> Arc<dyn Seams> {
    s.cloned().unwrap_or_else(|| Arc::new(Lanes))
}
