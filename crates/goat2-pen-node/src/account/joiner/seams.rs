//! Every call this part makes into another part of the account lane, or into a lane whose API is not on this part's
//! base, goes through one method of [`Seams`]. Each method is named after the Go function it stands for, with the Go
//! signature in its doc comment. The default bodies are the production seams: they call what the other lanes already
//! expose here, and otherwise answer [`not_connected`] (the P2-G integrator connects them after merging the parts).
//! Tests replace them with doubles ([`super::Options::seams`]).
//!
//! The data types below mirror, privately and only as far as this part reads them, types the `local` and `admission`
//! parts own (`login/client.go`, `account.go`, `mesh/account.go`); the integrator replaces them with those parts' own
//! types. Nothing here encodes them on the wire.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::fmt;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use goat2_pen_proto::login::Assertion;
use goat2_pen_proto::mesh::record::{Account as MeshAccount, LoginKey, Record};
use goat2_pen_store::forgets::PendingForget;
use goat2_pen_store::mesh_file::MeshFile;
use zeroize::Zeroizing;

use crate::account::Account;
use crate::membership::{JoinError, MeshLink, SessionError};

/// The answer of a seam whose part is not on this base yet.
pub(crate) fn not_connected(part: &str) -> String {
    format!("account part {part} is not connected yet")
}

/// `login.Start` (login/client.go:63-71).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Start {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub provider: String,
    pub interval: i64,
    pub expires_in: i64,
}

/// `login.AccountIdentity` (login/client.go:74-81).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountIdentity {
    pub provider: String,
    pub provider_sub: String,
    pub email: String,
    pub display_name: String,
    pub verified: bool,
    pub linked_at: i64,
}

/// `login.Account` (login/client.go:84-100).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenAccount {
    pub account_id: String,
    pub sub: String,
    pub email: String,
    pub provider: String,
    pub display_name: String,
    pub identities: Vec<AccountIdentity>,
}

impl TokenAccount {
    /// `CanonicalAccountID`: the account id, else the subject (legacy answers).
    pub fn canonical_account_id(&self) -> String {
        if self.account_id.is_empty() {
            self.sub.clone()
        } else {
            self.account_id.clone()
        }
    }
}

/// `login.OfferedMember` (login/client.go:102-108).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OfferedMember {
    pub node_id: String,
    pub sign_pub: String,
    pub noise_pub: String,
    pub name: String,
}

/// `login.OfferedMesh` (login/client.go:110-113).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OfferedMesh {
    pub mesh_id: String,
    pub members: Vec<OfferedMember>,
}

/// `login.Token` (login/client.go:116-122). The entitlement is a secret: it is zeroed when dropped.
#[derive(Debug, Clone, Default)]
pub struct Token {
    pub assertion: Option<Assertion>,
    pub account: TokenAccount,
    pub login_key: LoginKey,
    pub mesh: Option<OfferedMesh>,
    pub entitlement: Zeroizing<String>,
}

/// `login.RegisterResult` (login/client.go:559-566), the member this part reads.
#[derive(Debug, Clone, Default)]
pub struct RegisterResult {
    pub entitlement: Zeroizing<String>,
}

/// `login.EntitlementRefreshResult` (login/client.go:598-613), the member this part reads.
#[derive(Debug, Clone, Default)]
pub struct EntitlementRefresh {
    pub entitlement: Zeroizing<String>,
}

/// `login.VouchResult` (login/vouch.go:17-26), the members this part reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VouchResult {
    pub node_id: String,
    pub mesh_id: String,
}

/// `LocalAccountState` (account.go:738-746), as this part reads and builds it.
#[derive(Debug, Clone, Default)]
pub struct LocalAccountState {
    pub account_id: String,
    pub login_url: String,
    pub provider: String,
    pub identities: Vec<AccountIdentity>,
    pub push_device_ids: Vec<String>,
    pub entitlement_raw: Zeroizing<Vec<u8>>,
    pub mesh_vouched: bool,
}

/// `deleteIntent` (account.go:729-734, delete_intent.json).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteIntent {
    pub account_id: String,
    pub login_url: String,
    pub started_at_ms: i64,
    pub remote_deleted: bool,
}

/// `mesh.AccountOutcome` (mesh/account.go:328-339).
#[derive(Debug, Clone, Default)]
pub struct AccountOutcome {
    pub mesh_id: String,
    pub records: Vec<Record>,
    pub queued_id: String,
    pub queued_by: String,
    pub qr_request_id: String,
    pub qr_challenge: String,
    pub qr_expires_at: i64,
    pub qr_approver_node_id: String,
    pub qr_verify_code: String,
}

/// `AccountStatus` (account.go:1205-1221) as the answers embed it: its Go encoding (an object) and the members this
/// part reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountStatusView {
    /// json.Marshal of the whole status.
    pub json: Vec<u8>,
    /// json.Marshal of its `earlyAccess`, when set.
    pub early_access: Option<Vec<u8>>,
    pub login_url: String,
    pub account_id: String,
}

/// The errors of the login service client (login/client.go:124-247, login/vouch.go:28-48) and of the flows here, each
/// printing Go's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginErr {
    /// `ErrExpired`.
    Expired,
    /// `ErrDenied`.
    Denied,
    /// `ErrAssertionUsed`.
    AssertionUsed,
    /// `ErrAccountDeleting`.
    AccountDeleting,
    /// `ErrAccountNotFound`.
    AccountNotFound,
    /// `*ConflictError` (HTTP 409), wrapping its sentinel.
    Conflict {
        code: String,
        message: String,
        sentinel: Option<Box<LoginErr>>,
    },
    /// `*HTTPError`.
    Http { status: u16, body: String },
    /// `*DeviceLimitError`.
    DeviceLimit { limit: i64, active_hosts: i64 },
    /// `*VouchError`.
    Vouch { code: String, status: u16 },
    /// `errLoginFlightForgotten` (login_flight.go:48).
    Forgotten,
    /// `context.Canceled`.
    Canceled,
    /// `context.DeadlineExceeded`.
    DeadlineExceeded,
    /// Any other error, with its text.
    Other(String),
}

impl LoginErr {
    /// errors.Is(err, target) for the sentinels, through a conflict's wrapped sentinel.
    pub fn is(&self, target: &LoginErr) -> bool {
        if self == target {
            return true;
        }
        match self {
            LoginErr::Conflict {
                sentinel: Some(s), ..
            } => s.is(target),
            _ => false,
        }
    }

    /// errors.As(err, &*ConflictError).
    pub fn is_conflict(&self) -> bool {
        matches!(self, LoginErr::Conflict { .. })
    }

    /// A context error (Canceled or DeadlineExceeded).
    pub fn is_context(&self) -> bool {
        matches!(self, LoginErr::Canceled | LoginErr::DeadlineExceeded)
    }
}

impl fmt::Display for LoginErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoginErr::Expired => f.write_str("the sign-in code expired; run goat2-pen login again"),
            LoginErr::Denied => f.write_str("the sign-in was denied"),
            LoginErr::AssertionUsed => {
                f.write_str("this sign-in was already used to register; run goat2-pen login again")
            }
            LoginErr::AccountDeleting => f.write_str("this account is currently being deleted"),
            LoginErr::AccountNotFound => f.write_str("account not found"),
            LoginErr::Conflict {
                code,
                message,
                sentinel,
            } => {
                if !message.is_empty() {
                    f.write_str(message)
                } else if let Some(s) = sentinel {
                    s.fmt(f)
                } else if !code.is_empty() {
                    write!(f, "login conflict ({code})")
                } else {
                    f.write_str("login conflict (409)")
                }
            }
            LoginErr::Http { status, body } => {
                write!(f, "login service answered {status}: {}", body.trim())
            }
            LoginErr::DeviceLimit {
                limit,
                active_hosts,
            } => write!(f, "login: device limit reached ({active_hosts}/{limit})"),
            LoginErr::Vouch { code, status } => {
                write!(f, "login: vouch denied ({status}: {code})")
            }
            LoginErr::Forgotten => f.write_str(super::flights::FORGOTTEN),
            LoginErr::Canceled => f.write_str("context canceled"),
            LoginErr::DeadlineExceeded => f.write_str("context deadline exceeded"),
            LoginErr::Other(s) => f.write_str(s),
        }
    }
}

impl From<String> for LoginErr {
    fn from(s: String) -> Self {
        LoginErr::Other(s)
    }
}

/// A guard `setLocalAccountStateGuarded` runs under `acctSave` before it writes.
pub type StateGuard<'a> = &'a (dyn Fn() -> Result<(), LoginErr> + Send + Sync);

/// What `revokeAllServiceClientsWithIDs` answers: the clients revoked, the sessions closed and the client ids.
pub type Revoked = (usize, usize, Vec<String>);

fn session_not_connected(part: &str) -> JoinError {
    JoinError::Session(SessionError::other(not_connected(part)))
}

/// What this part needs from the parts and lanes beside it. See the module docs.
#[allow(unused_variables)]
pub trait Seams: Send + Sync {
    // ---- part local (account.go, entitlement_refresh.go, login/client.go) ----

    /// `func (d *Daemon) AccountStatus() AccountStatus` (account.go).
    fn account_status(&self, acct: &Account) -> Result<AccountStatusView, String> {
        Err(not_connected("local"))
    }

    /// `func resolveLoginURL(override, saved string) string` (account.go:1447-1459).
    fn resolve_login_url(&self, acct: &Account, over: &str, saved: &str) -> Result<String, String> {
        Err(not_connected("local"))
    }

    /// `func validPushGatewayURL(raw string) (string, error)`; `Err` carries Go's error text.
    fn valid_push_gateway_url(&self, acct: &Account, raw: &str) -> Result<String, String> {
        Err(not_connected("local"))
    }

    /// `func (d *Daemon) nodeName() string`.
    fn node_name(&self, acct: &Account) -> Result<String, String> {
        Err(not_connected("local"))
    }

    /// `func (c *Client) StartWithProvider(ctx, id, name, provider string) (Start, error)`.
    fn start_with_provider<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        name: &'a str,
        provider: &'a str,
    ) -> BoxFuture<'a, Result<Start, LoginErr>> {
        Box::pin(async { Err(LoginErr::Other(not_connected("local"))) })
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
        Box::pin(async { Err(LoginErr::Other(not_connected("local"))) })
    }

    /// `func (c *Client) RegisterWithResult(ctx, id, a *Assertion, meshID string) (*RegisterResult, error)`.
    fn register_with_result<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        assertion: Option<&'a Assertion>,
        mesh_id: &'a str,
    ) -> BoxFuture<'a, Result<RegisterResult, LoginErr>> {
        Box::pin(async { Err(LoginErr::Other(not_connected("local"))) })
    }

    /// `func (c *Client) RefreshEntitlement(ctx, id, accountID string, now time.Time) (*EntitlementRefreshResult, error)`.
    fn refresh_entitlement<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        account_id: &'a str,
    ) -> BoxFuture<'a, Result<EntitlementRefresh, LoginErr>> {
        Box::pin(async { Err(LoginErr::Other(not_connected("local"))) })
    }

    /// `func (c *Client) DeleteAccount(ctx, id, accountID string, now time.Time) (DeleteAccountResponse, error)`.
    fn delete_account<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        account_id: &'a str,
    ) -> BoxFuture<'a, Result<(), LoginErr>> {
        Box::pin(async { Err(LoginErr::Other(not_connected("local"))) })
    }

    /// `func (c *Client) Vouch(ctx, id, accountID, meshID string, memberSignPub, memberNoisePub []byte, name string,
    /// now time.Time) (*VouchResult, error)`.
    #[allow(clippy::too_many_arguments)]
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
        Box::pin(async { Err(LoginErr::Other(not_connected("local"))) })
    }

    /// `func (d *Daemon) setLocalAccountState(ctx, st *LocalAccountState) error`; `cancelled` is `ctx.Err() != nil`.
    fn set_local_account_state(
        &self,
        acct: &Account,
        cancelled: bool,
        st: &LocalAccountState,
    ) -> Result<(), LoginErr> {
        Err(LoginErr::Other(not_connected("local")))
    }

    /// `func (d *Daemon) setLocalAccountStateGuarded(ctx, st *LocalAccountState, guard func() error) error`.
    fn set_local_account_state_guarded(
        &self,
        acct: &Account,
        cancelled: bool,
        st: &LocalAccountState,
        guard: StateGuard<'_>,
    ) -> Result<(), LoginErr> {
        Err(LoginErr::Other(not_connected("local")))
    }

    /// `func (d *Daemon) loadDeleteIntent() (*deleteIntent, bool, error)`.
    fn load_delete_intent(&self, acct: &Account) -> Result<Option<DeleteIntent>, String> {
        Err(not_connected("local"))
    }

    /// `func (d *Daemon) saveDeleteIntent(intent deleteIntent) error`.
    fn save_delete_intent(&self, acct: &Account, intent: &DeleteIntent) -> Result<(), String> {
        Err(not_connected("local"))
    }

    /// `func (d *Daemon) removeDeleteIntent() error`.
    fn remove_delete_intent(&self, acct: &Account) -> Result<(), String> {
        Err(not_connected("local"))
    }

    /// `func (d *Daemon) pokeEntitlementRefresh()`.
    fn poke_entitlement_refresh(&self, acct: &Account) {}

    /// `func (d *Daemon) entitlementToken() string`.
    fn entitlement_token(&self, acct: &Account) -> Result<Zeroizing<String>, String> {
        Err(not_connected("local"))
    }

    /// `func entitlementAllowsRelay(rawJWT string) bool` (entitlement_refresh.go:62-65).
    fn entitlement_allows_relay(&self, raw_jwt: &str) -> Result<bool, String> {
        Err(not_connected("local"))
    }

    /// `func EntitlementRefusesRelay(rawJWT string) bool` (entitlement_refresh.go:121-124).
    fn entitlement_refuses_relay(&self, raw_jwt: &str) -> Result<bool, String> {
        Err(not_connected("local"))
    }

    /// `d.localAcct` read under `d.mu` (a copy; `None` when signed out).
    fn local_account(&self, acct: &Account) -> Result<Option<LocalAccountState>, String> {
        Err(not_connected("local"))
    }

    /// `d.localAcct.PushDeviceIDs = nil` under `d.mu` (account.go:2200-2204).
    fn clear_push_device_ids(&self, acct: &Account) -> Result<(), String> {
        Err(not_connected("local"))
    }

    /// Step 5's hold of `d.mu` (account.go:2271-2279): `clearEntitlementCountsLocked`, the cached entitlement zeroed,
    /// the identities and push devices dropped and `d.localAcct = nil`. The caller holds `acctSave`.
    fn clear_local_account_locked(&self, acct: &Account) -> Result<(), String> {
        Err(not_connected("local"))
    }

    /// `func (d *Daemon) persistLocalAccountState(nil) error` (the caller holds `acctSave`).
    fn persist_local_account_state_none(&self, acct: &Account) -> Result<(), String> {
        Err(not_connected("local"))
    }

    /// `func (d *Daemon) persistEntitlementToken(nil) error` (the caller holds `acctSave`).
    fn persist_entitlement_token_none(&self, acct: &Account) -> Result<(), String> {
        Err(not_connected("local"))
    }

    /// `func (d *Daemon) setDeletionHold(on bool) error` (the caller holds the link lifecycle lock, Go's `relaysMu`).
    fn set_deletion_hold(&self, acct: &Account, on: bool) -> Result<(), String> {
        Err(not_connected("local"))
    }

    /// `func (d *Daemon) signedIn() bool`.
    fn signed_in(&self, acct: &Account) -> Result<bool, String> {
        Err(not_connected("local"))
    }

    /// `func (d *Daemon) deletionHolds() bool`.
    fn deletion_holds(&self, acct: &Account) -> Result<bool, String> {
        Err(not_connected("local"))
    }

    /// `func (d *Daemon) isSignedOutMarker() bool`.
    fn is_signed_out_marker(&self, acct: &Account) -> Result<bool, String> {
        Err(not_connected("local"))
    }

    /// `d.opt.OnPushRevoke != nil`.
    fn push_revoker_configured(&self, acct: &Account) -> bool {
        true
    }

    /// `d.opt.OnPushRevoke(ctx, accountID, deviceIDs) error`.
    fn on_push_revoke<'a>(
        &'a self,
        acct: &'a Account,
        account_id: &'a str,
        devices: &'a [String],
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Err(not_connected("local")) })
    }

    /// `d.relayReachedUp.Store(false); d.relayLastUp.Store(0)` of `beginAccountDeletion` (account.go:1021-1022;
    /// lane P2-C's links keep those).
    fn forget_relay_reached_up(&self, acct: &Account) -> Result<(), String> {
        Err(not_connected("links (relayReachedUp)"))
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
        Box::pin(async { Err(session_not_connected("admission")) })
    }

    /// `func mesh.RefreshAccountQR(ctx, l Link) (AccountOutcome, error)`.
    fn refresh_account_qr<'a>(
        &'a self,
        acct: &'a Account,
        link: MeshLink,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'a, Result<AccountOutcome, JoinError>> {
        Box::pin(async { Err(session_not_connected("admission")) })
    }

    /// `func (d *Daemon) bindAccount(ctx, nil) ([]PushResult, error)` (the unbind of an account deletion).
    fn unbind_account<'a>(&'a self, acct: &'a Account) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Err(not_connected("admission")) })
    }

    /// `func (d *Daemon) bindAccountAndApply(ctx, a *mesh.Account, st *LocalAccountState) ([]PushResult, error)`.
    fn bind_account_and_apply<'a>(
        &'a self,
        acct: &'a Account,
        binding: &'a MeshAccount,
        st: &'a LocalAccountState,
    ) -> BoxFuture<'a, Result<(), LoginErr>> {
        Box::pin(async { Err(LoginErr::Other(not_connected("admission"))) })
    }

    /// `func (b *pendingBook) clearAll() (int, error)`.
    fn pending_clear_all(&self, acct: &Account) -> Result<usize, String> {
        Err(not_connected("admission"))
    }

    /// `func (b *forgetBook) clearAll() (int, error)`.
    fn forgets_clear_all(&self, acct: &Account) -> Result<usize, String> {
        Err(not_connected("admission"))
    }

    /// `func (b *forgetBook) add(list []PendingForget) error`.
    fn forgets_add(&self, acct: &Account, list: Vec<PendingForget>) -> Result<(), String> {
        Err(not_connected("admission"))
    }

    /// `func (d *Daemon) closeAllAccountSessions() int` (account.go:2351-2362: the account desk's slots, closed 4401).
    fn close_all_account_sessions(&self, acct: &Account) -> Result<usize, String> {
        Err(not_connected("admission"))
    }

    // ---- part codes (boundinvite.go, codejoin.go) ----

    /// `func (b *inviteBook) CancelAllLive(now time.Time) (int, error)`.
    fn cancel_all_live_invites(&self, acct: &Account, now_ms: i64) -> Result<usize, String> {
        Err(not_connected("codes"))
    }

    /// `func (d *Daemon) hasActiveCodeJoins() bool` (account_join.go:206-211).
    fn has_active_code_joins(&self, acct: &Account) -> Result<bool, String> {
        Err(not_connected("codes"))
    }

    // ---- lanes beside this one ----

    /// `func (d *Daemon) replaceMesh(s *mesh.Store, relays []string, name string) error` (ops.go; lane P2-B's
    /// `Membership::replace`, private to it on this base).
    fn replace_mesh(&self, acct: &Account, store: MeshFile, name: &str) -> Result<(), String> {
        Err(not_connected("membership (replaceMesh)"))
    }

    /// `func (d *Daemon) revokeAllServiceClientsWithIDs() (clientsRevoked, sessionsClosed int, clientIDs []string)`
    /// (account.go:2383-2420; lane P2-E's registrations). Without the services lane, Go's answer with none.
    fn revoke_all_service_clients_with_ids<'a>(
        &'a self,
        acct: &'a Account,
    ) -> BoxFuture<'a, Result<Revoked, String>> {
        Box::pin(async move {
            if acct.hooks.services().is_none() {
                return Ok((0, 0, Vec::new()));
            }
            Err(not_connected("services (revokeAllServiceClientsWithIDs)"))
        })
    }

    /// `func (d *Daemon) clearServiceInvites() int` (account.go:2364-2376). Without the services lane, none.
    fn clear_service_invites(&self, acct: &Account) -> Result<usize, String> {
        if acct.hooks.services().is_none() {
            return Ok(0);
        }
        Err(not_connected("services (clearServiceInvites)"))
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
