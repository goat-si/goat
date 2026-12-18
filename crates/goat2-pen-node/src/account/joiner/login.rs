//! Device sign-in (`account.go:1418-1778`): `AccountLogin` starts a device flow (or answers Apple's native
//! guidance), `AccountLoginCompleteDevice(WithOptions)` completes one as the code's single flight, and
//! `redeemDeviceCode` polls the code, then registers and binds the account, or joins the account's existing mesh.
//!
//! Owner: lane P2-G (account), part `joiner`.

use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::control::goencode::marshal;
use goat2_pen_proto::login::{PROVIDER_APPLE, PROVIDER_GOOGLE, valid_provider};
use goat2_pen_proto::mesh::record::Account as MeshAccount;
use tokio::time::Instant;
use zeroize::Zeroizing;

use super::flights::{
    LOGIN_START_DEFAULT_LIFE_MS, LOGIN_START_GRACE_MS, Redeemed, device_login_key, login_start_key,
};
use super::seams::{AccountIdentity, AccountStatusView, LocalAccountState, LoginErr, Start, Token};
use super::status::AccountMeshJoinStatus;
use crate::account::Account;

/// `login.NoServiceYet` (login/login.go:26).
pub const NO_SERVICE_YET: &str = "No login service URL is set; pass --login-url <https://...>";
/// Apple's answer to a device flow (account.go:1734).
pub const APPLE_NATIVE_MESSAGE: &str = "Apple Sign-In requires a native Apple identity token exchange via /v1/apple/signin rather than device flow.";
/// Go's encoding of a zero `AccountStatus`.
const ZERO_ACCOUNT_STATUS: &[u8] =
    br#"{"bound":false,"signedIn":false,"acctGen":0,"deleting":false,"uplink":""}"#;

/// `AccountLoginResult` (account.go:1418-1432), the answer of `account.login` and `account.login.complete`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountLoginResult {
    pub provider: String,
    pub login_url: String,
    pub verification_uri: String,
    pub user_code: String,
    pub device_code: String,
    pub interval: i64,
    pub expires_in: i64,
    pub expires_at: i64,
    pub native_required: bool,
    pub message: String,
    pub account: AccountStatusView,
    pub early_access: Option<Vec<u8>>,
    pub mesh_join: Option<AccountMeshJoinStatus>,
}

fn push_str(out: &mut Vec<u8>, key: &str, v: &str) {
    out.extend_from_slice(format!(",\"{key}\":").as_bytes());
    out.extend(marshal(&v).unwrap_or_default());
}

fn push_int(out: &mut Vec<u8>, key: &str, v: i64) {
    out.extend_from_slice(format!(",\"{key}\":{v}").as_bytes());
}

impl AccountLoginResult {
    /// json.Marshal of the result: Go's member order and omitempty, the account status as its own encoding.
    pub fn go_json(&self) -> Vec<u8> {
        let mut out = b"{\"provider\":".to_vec();
        out.extend(marshal(&self.provider).unwrap_or_default());
        push_str(&mut out, "loginUrl", &self.login_url);
        if !self.verification_uri.is_empty() {
            push_str(&mut out, "verificationUri", &self.verification_uri);
        }
        if !self.user_code.is_empty() {
            push_str(&mut out, "userCode", &self.user_code);
        }
        if !self.device_code.is_empty() {
            push_str(&mut out, "deviceCode", &self.device_code);
        }
        if self.interval != 0 {
            push_int(&mut out, "interval", self.interval);
        }
        if self.expires_in != 0 {
            push_int(&mut out, "expiresIn", self.expires_in);
        }
        if self.expires_at != 0 {
            push_int(&mut out, "expiresAt", self.expires_at);
        }
        if self.native_required {
            out.extend_from_slice(b",\"nativeRequired\":true");
        }
        if !self.message.is_empty() {
            push_str(&mut out, "message", &self.message);
        }
        out.extend_from_slice(b",\"account\":");
        if self.account.json.is_empty() {
            out.extend_from_slice(ZERO_ACCOUNT_STATUS);
        } else {
            out.extend_from_slice(&self.account.json);
        }
        if let Some(e) = &self.early_access {
            out.extend_from_slice(b",\"earlyAccess\":");
            out.extend_from_slice(e);
        }
        if let Some(m) = &self.mesh_join {
            out.extend_from_slice(b",\"meshJoin\":");
            out.extend(marshal(m).unwrap_or_default());
        }
        out.push(b'}');
        out
    }

    /// The answer line (json.Encoder's trailing LF).
    pub fn go_line(&self) -> Vec<u8> {
        let mut b = self.go_json();
        b.push(b'\n');
        b
    }
}

/// Runs `fut` under `ctx`: a cancel ends it with Go's `context.Canceled`.
pub(crate) async fn under<T>(
    ctx: &Cancel,
    fut: impl std::future::Future<Output = Result<T, LoginErr>>,
) -> Result<T, LoginErr> {
    tokio::select! {
        x = fut => x,
        () = ctx.cancelled() => Err(LoginErr::Canceled),
    }
}

/// The identities of a token (account.go:1607-1615): the service's, else one made of its subject.
pub(crate) fn token_identities(tok: &Token, prov: &str) -> Vec<AccountIdentity> {
    if tok.account.identities.is_empty() && !tok.account.sub.is_empty() {
        return vec![AccountIdentity {
            provider: prov.to_owned(),
            provider_sub: tok.account.sub.clone(),
            email: tok.account.email.clone(),
            display_name: tok.account.display_name.clone(),
            ..AccountIdentity::default()
        }];
    }
    tok.account.identities.clone()
}

/// `buildLocalAccountState` (account_join.go:387-408, and the same lines of redeemDeviceCode).
pub(crate) fn build_local_account_state(
    tok: &Token,
    prov: &str,
    login_url: &str,
) -> LocalAccountState {
    let ent = tok.entitlement.trim();
    LocalAccountState {
        account_id: tok.account.canonical_account_id(),
        provider: prov.to_owned(),
        login_url: login_url.to_owned(),
        identities: token_identities(tok, prov),
        entitlement_raw: Zeroizing::new(ent.as_bytes().to_vec()),
        ..LocalAccountState::default()
    }
}

fn trimmed(s: &str) -> Option<Zeroizing<Vec<u8>>> {
    let s = s.trim();
    (!s.is_empty()).then(|| Zeroizing::new(s.as_bytes().to_vec()))
}

impl Account {
    /// The daemon clock in ms.
    pub(crate) fn now_ms(&self) -> i64 {
        self.core.now_ms()
    }

    /// `AccountStatus` for an answer.
    pub(crate) fn status_view(&self) -> Result<AccountStatusView, LoginErr> {
        self.joiner
            .seams
            .account_status(self)
            .map_err(LoginErr::Other)
    }

    /// Fills `res`'s account, early access and (when `join`) mesh join from the current status.
    pub(crate) fn fill_status(
        &self,
        res: &mut AccountLoginResult,
        join: bool,
    ) -> Result<(), LoginErr> {
        res.account = self.status_view()?;
        res.early_access.clone_from(&res.account.early_access);
        if join {
            res.mesh_join = self.account_join_status();
        }
        Ok(())
    }

    /// `checkNotDeletingOrForgotten` (account_join.go:680-691) and `checkCanBind` (account.go:1583-1595).
    pub(crate) fn check_not_deleting_or_forgotten(&self, ctx: &Cancel) -> Result<(), LoginErr> {
        if ctx.is_cancelled() {
            return Err(LoginErr::Forgotten);
        }
        self.check_no_deletion()
    }

    /// The deletion half of the checks: a deletion running, or an unfinished remote deletion on disk.
    pub(crate) fn check_no_deletion(&self) -> Result<(), LoginErr> {
        if self.is_account_deleting() {
            return Err(LoginErr::AccountDeleting);
        }
        // Go ignores a load error here (account.go:1590).
        if let Ok(Some(intent)) = self.joiner.seams.load_delete_intent(self)
            && !intent.remote_deleted
        {
            // Never silently drop an unfinished remote account deletion on a fresh sign-in.
            return Err(LoginErr::AccountDeleting);
        }
        Ok(())
    }

    /// `resolveLoginURL` then `validPushGatewayURL`, with Go's errors.
    fn login_url_for(&self, over: &str, saved: &str) -> Result<String, LoginErr> {
        let u = self.joiner.seams.resolve_login_url(self, over, saved)?;
        if u.is_empty() {
            return Err(LoginErr::Other(NO_SERVICE_YET.into()));
        }
        self.joiner
            .seams
            .valid_push_gateway_url(self, &u)
            .map_err(|e| LoginErr::Other(format!("daemon: invalid login url: {e}")))
    }

    /// `AccountLogin` (`wait` false) and `AccountLoginComplete` (`wait` true): `accountLogin`.
    pub async fn account_login(
        &self,
        ctx: &Cancel,
        provider: &str,
        login_url: &str,
        wait: bool,
    ) -> Result<AccountLoginResult, LoginErr> {
        if self.is_account_deleting() {
            return Err(LoginErr::AccountDeleting);
        }
        let mut provider = provider.trim().to_lowercase();
        if provider.is_empty() {
            provider = PROVIDER_GOOGLE.into();
        }
        if !valid_provider(&provider) {
            return Err(LoginErr::Other(format!(
                "unsupported account provider {}",
                go_quote(provider.as_bytes())
            )));
        }
        let login_url = self.login_url_for(login_url, "")?;
        if provider == PROVIDER_APPLE {
            return Ok(AccountLoginResult {
                provider: PROVIDER_APPLE.into(),
                login_url,
                native_required: true,
                message: APPLE_NATIVE_MESSAGE.into(),
                account: self.status_view()?,
                ..AccountLoginResult::default()
            });
        }
        // Read before the service is asked: a sign-out while it answers ends this sign-in (#5558).
        let fence = self.joiner.flights.fence_now();
        let name = self.joiner.seams.node_name(self)?;
        let mut st = under(
            ctx,
            self.joiner
                .seams
                .start_with_provider(self, &login_url, &name, &provider),
        )
        .await?;
        st.device_code = st.device_code.trim().to_owned();
        let mut life = st.expires_in.saturating_mul(1000);
        if life <= 0 {
            life = LOGIN_START_DEFAULT_LIFE_MS;
        }
        let now = self.now_ms();
        if let Err(e) = self.joiner.flights.note_start(
            &st.device_code,
            fence,
            now + life + LOGIN_START_GRACE_MS,
            now,
        ) {
            if e == LoginErr::Forgotten {
                return Err(e);
            }
            self.core.log(&format!(
                "device login started, but not kept across a restart: {e}"
            ));
        }
        let prov = if st.provider.is_empty() {
            provider
        } else {
            st.provider.clone()
        };
        if wait {
            return self
                .account_login_complete_device_with_options(ctx, &prov, &login_url, st, false)
                .await;
        }
        let expires_at = if st.expires_in > 0 {
            self.now_ms() + st.expires_in * 1000
        } else {
            0
        };
        Ok(AccountLoginResult {
            provider: prov,
            login_url,
            verification_uri: st.verification_uri,
            user_code: st.user_code,
            device_code: st.device_code,
            interval: st.interval,
            expires_in: st.expires_in,
            expires_at,
            account: self.status_view()?,
            ..AccountLoginResult::default()
        })
    }

    /// `AccountLoginCompleteDeviceWithOptions`: completes an already-started device flow, carrying the host's
    /// solo-mesh hint (whether `<data_dir>/mesh/phones.json` lists paired devices).
    pub async fn account_login_complete_device_with_options(
        &self,
        ctx: &Cancel,
        provider: &str,
        login_url: &str,
        mut st: Start,
        has_host_phones: bool,
    ) -> Result<AccountLoginResult, LoginErr> {
        if self.is_account_deleting() {
            return Err(LoginErr::AccountDeleting);
        }
        let mut provider = provider.trim().to_lowercase();
        if provider.is_empty() {
            provider = st.provider.trim().to_lowercase();
        }
        if provider.is_empty() {
            provider = PROVIDER_GOOGLE.into();
        }
        if provider == PROVIDER_APPLE {
            return Err(LoginErr::Other(
                "apple sign-in requires a native identity token exchange, not device flow".into(),
            ));
        }
        if !valid_provider(&provider) {
            return Err(LoginErr::Other(format!(
                "unsupported account provider {}",
                go_quote(provider.as_bytes())
            )));
        }
        let saved = self.status_view()?.login_url;
        let login_url = self.login_url_for(login_url, &saved)?;
        st.device_code = st.device_code.trim().to_owned();
        if st.device_code.is_empty() {
            return Err(LoginErr::Other(
                "deviceCode is required to complete device login".into(),
            ));
        }
        if st.interval < 1 {
            st.interval = 2;
        }
        if st.expires_in <= 0 {
            st.expires_in = 600;
        }
        let mut prov = st.provider.trim().to_lowercase();
        if prov.is_empty() {
            prov.clone_from(&provider);
        }
        let res = AccountLoginResult {
            provider: prov.clone(),
            login_url: login_url.clone(),
            verification_uri: st.verification_uri.clone(),
            user_code: st.user_code.clone(),
            device_code: st.device_code.clone(),
            interval: st.interval,
            expires_in: st.expires_in,
            expires_at: self.now_ms() + st.expires_in * 1000,
            account: self.status_view()?,
            ..AccountLoginResult::default()
        };
        let deadline =
            Instant::now() + std::time::Duration::from_secs(st.expires_in.unsigned_abs());
        let key = device_login_key(&login_url, &prov, &st.device_code);
        let start = login_start_key(&st.device_code);
        let now = || self.now_ms();
        let fill = |r: &mut AccountLoginResult| self.fill_status(r, false);
        let (res, err) = self
            .joiner
            .flights
            .complete_device_once(
                ctx,
                key,
                start,
                res.clone(),
                deadline,
                &now,
                &fill,
                |flight| {
                    let (res, st, prov, login_url) =
                        (res.clone(), st.clone(), prov.clone(), login_url.clone());
                    async move {
                        self.redeem_device_code(
                            &flight,
                            res,
                            &st,
                            &prov,
                            &login_url,
                            deadline,
                            has_host_phones,
                        )
                        .await
                    }
                },
            )
            .await;
        match err {
            Some(e) => Err(e),
            None => Ok(res),
        }
    }

    /// `redeemDeviceCode`: polls `st`'s device code until the sign-in finishes or `deadline` passes, then registers
    /// and binds the account, or joins the account's other mesh. `redeemed`: the service handed the token out.
    #[allow(clippy::too_many_arguments)]
    async fn redeem_device_code(
        &self,
        ctx: &Cancel,
        mut res: AccountLoginResult,
        st: &Start,
        prov: &str,
        login_url: &str,
        deadline: Instant,
        has_host_phones: bool,
    ) -> Redeemed {
        let seams = &self.joiner.seams;
        // The deadline bounds the polling only: a poll the service answers after it still signs in (#4131).
        let waited = tokio::select! {
            x = seams.wait(self, login_url, st, deadline) => x,
            () = ctx.cancelled() => Err(LoginErr::Canceled),
        };
        let tok = match waited {
            Ok(t) => t,
            Err(e) => return (res, false, Some(e)),
        };
        if let Err(e) = self.check_not_deleting_or_forgotten(ctx) {
            return (res, true, Some(e));
        }
        // An account that owns another mesh branches into the fail-closed join flow before anything registers,
        // claims an owner lineage or writes the local state.
        let cur_mesh = self.core.view().mesh_id.clone();
        if let Some(m) = &tok.mesh
            && !m.mesh_id.is_empty()
            && m.mesh_id != cur_mesh
        {
            return self
                .start_account_join_flow(ctx, res, &tok, prov, login_url, has_host_phones)
                .await;
        }
        // Joining or binding this mesh supersedes any stale background join status.
        self.cancel_account_join_non_blocking(true);
        let mut local = build_local_account_state(&tok, prov, login_url);
        let mesh_id = self.core.view().mesh_id.clone();
        let done = if mesh_id.is_empty() {
            self.bind_solo(ctx, &local)
        } else {
            self.register_and_bind(ctx, &tok, prov, login_url, &mesh_id, &mut local)
                .await
        };
        if let Err(e) = done {
            return (res, true, Some(e));
        }
        seams.poke_entitlement_refresh(self);
        let joined = tok
            .mesh
            .as_ref()
            .is_some_and(|m| !m.mesh_id.is_empty() && m.mesh_id == mesh_id);
        if !mesh_id.is_empty() {
            self.set_account_join_status(Some(AccountMeshJoinStatus {
                member_count: self.core.view().members.len(),
                ..AccountMeshJoinStatus::new(
                    if joined { "joined" } else { "bound" },
                    &mesh_id,
                    "",
                    &self.id.fingerprint(),
                )
            }));
        }
        if let Err(e) = self.fill_status(&mut res, true) {
            return (res, true, Some(e));
        }
        (res, true, None)
    }

    /// The branch of a node in no mesh yet: only the local state is written (account.go:1682-1689).
    fn bind_solo(&self, ctx: &Cancel, local: &LocalAccountState) -> Result<(), LoginErr> {
        self.check_not_deleting_or_forgotten(ctx)?;
        self.joiner
            .seams
            .set_local_account_state(self, ctx.is_cancelled(), local)
    }

    /// Registers this node under its own mesh and binds the account to it (account.go:1627-1681).
    async fn register_and_bind(
        &self,
        ctx: &Cancel,
        tok: &Token,
        prov: &str,
        login_url: &str,
        mesh_id: &str,
        local: &mut LocalAccountState,
    ) -> Result<(), LoginErr> {
        let seams = &self.joiner.seams;
        let reg = under(
            ctx,
            seams.register_with_result(self, login_url, tok.assertion.as_ref(), mesh_id),
        )
        .await;
        match reg {
            Err(e) if !e.is(&LoginErr::AssertionUsed) => return Err(e),
            Err(_) => {
                // The assertion already registered this node: fetch the relay-allowed token by refresh.
                if let Some(ent) = self.refreshed(ctx, login_url, &local.account_id).await {
                    local.entitlement_raw = ent;
                }
            }
            Ok(r) => {
                if let Some(ent) = trimmed(&r.entitlement) {
                    // The register's fresh token replaces the fail-closed one of the sign-in.
                    local.entitlement_raw = ent;
                } else if !self.allows_relay(&local.entitlement_raw)
                    && let Some(ent) = self.refreshed(ctx, login_url, &local.account_id).await
                {
                    local.entitlement_raw = ent;
                }
            }
        }
        // A fresh verified sign-up after a deletion of this account in this process claims the next generation.
        self.claim_next_lineage(&tok.account.sub, mesh_id)?;
        let binding = MeshAccount {
            login_url: login_url.to_owned(),
            login_key: tok.login_key.clone(),
            sub: tok.account.sub.clone(),
            account_id: tok.account.account_id.clone(),
            provider: prov.to_owned(),
        };
        // Re-checked right before the local state changes, so a sign-out or deletion meanwhile wins.
        self.check_not_deleting_or_forgotten(ctx)?;
        seams.set_local_account_state(self, ctx.is_cancelled(), local)?;
        under(ctx, seams.bind_account_and_apply(self, &binding, local)).await
    }

    /// `cl.RefreshEntitlement`'s token when it answers one (its errors are dropped, as Go does).
    pub(crate) async fn refreshed(
        &self,
        ctx: &Cancel,
        login_url: &str,
        account_id: &str,
    ) -> Option<Zeroizing<Vec<u8>>> {
        let r = under(
            ctx,
            self.joiner
                .seams
                .refresh_entitlement(self, login_url, account_id),
        )
        .await
        .ok()?;
        trimmed(&r.entitlement)
    }

    /// `entitlementAllowsRelay` of a raw token (an empty one allows nothing).
    pub(crate) fn allows_relay(&self, raw: &[u8]) -> bool {
        !raw.is_empty()
            && std::str::from_utf8(raw)
                .ok()
                .and_then(|t| self.joiner.seams.entitlement_allows_relay(t).ok())
                .unwrap_or(false)
    }

    /// The owner lineage claim of a re-sign-up (account.go:1649-1660, account_join.go:877-896).
    pub(crate) fn claim_next_lineage(&self, sub: &str, mesh_id: &str) -> Result<(), LoginErr> {
        if sub.is_empty() {
            return Ok(());
        }
        let Some(hooks) = self.hooks.clients() else {
            return Ok(());
        };
        if let Some(max) = hooks.tombstone_max_gen(sub) {
            hooks
                .claim_owner_lineage(sub, mesh_id, mesh_id, max + 1)
                .map_err(LoginErr::Other)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_encodes_as_go() {
        let r = AccountLoginResult {
            provider: "google".into(),
            login_url: "https://login.example".into(),
            verification_uri: "https://x/device?a=1&b=<2>".into(),
            user_code: "ABCD".into(),
            device_code: "dc".into(),
            interval: 2,
            expires_in: 600,
            expires_at: 1_700_000_000_000,
            account: AccountStatusView {
                json: br#"{"bound":true}"#.to_vec(),
                ..AccountStatusView::default()
            },
            early_access: Some(br#"{"tier":"free"}"#.to_vec()),
            mesh_join: Some(AccountMeshJoinStatus::new("bound", "m", "", "fp")),
            ..AccountLoginResult::default()
        };
        assert_eq!(
            String::from_utf8(r.go_json()).unwrap(),
            r#"{"provider":"google","loginUrl":"https://login.example","verificationUri":"https://x/device?a=1\u0026b=\u003c2\u003e","userCode":"ABCD","deviceCode":"dc","interval":2,"expiresIn":600,"expiresAt":1700000000000,"account":{"bound":true},"earlyAccess":{"tier":"free"},"meshJoin":{"state":"bound","meshId":"m","fingerprint":"fp"}}"#
        );
        let apple = AccountLoginResult {
            provider: "apple".into(),
            native_required: true,
            message: APPLE_NATIVE_MESSAGE.into(),
            ..AccountLoginResult::default()
        };
        assert_eq!(
            String::from_utf8(apple.go_line()).unwrap(),
            format!(
                "{{\"provider\":\"apple\",\"loginUrl\":\"\",\"nativeRequired\":true,\"message\":\"{APPLE_NATIVE_MESSAGE}\",\"account\":{}}}\n",
                String::from_utf8_lossy(ZERO_ACCOUNT_STATUS)
            )
        );
    }

    #[test]
    fn local_state_from_a_token() {
        let tok = Token {
            account: super::super::seams::TokenAccount {
                sub: "sub-1".into(),
                email: "a@b".into(),
                display_name: "A".into(),
                ..Default::default()
            },
            entitlement: Zeroizing::new("  jwt  ".into()),
            ..Token::default()
        };
        let st = build_local_account_state(&tok, "github", "https://l");
        assert_eq!(st.account_id, "sub-1");
        assert_eq!(&st.entitlement_raw[..], b"jwt");
        assert_eq!(st.identities.len(), 1);
        assert_eq!(st.identities[0].provider, "github");
        assert_eq!(st.identities[0].provider_sub, "sub-1");
        let none = build_local_account_state(&Token::default(), "google", "");
        assert!(none.identities.is_empty() && none.entitlement_raw.is_empty());
    }
}
