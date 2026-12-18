//! The entitlement the uplinks present, what its claims say, and the loop that refreshes it before it expires or
//! after a relay refused it.
//!
//! Ports `pen/internal/daemon/entitlement_refresh.go` (all of it) and `account.go:1223-1320`
//! (`decodeEntitlementEarlyAccess`). [`EntitlementCell`] is Go's `localAcct` (under `d.mu`), the counts cache and the
//! two one-slot channels `entRefreshCh` / `entAuthRejectedCh`: [`super::super::AccountLane::new`] makes it before
//! install so P2-C's `LinkOptions::entitlement` can hold it.
//!
//! Owner: lane P2-G (account), part `local`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use goat2_pen_proto::control::answers::AccountEarlyAccess;
use goat2_pen_proto::strictjson::Value;
use tokio::sync::Notify;
use zeroize::Zeroizing;

use super::super::Account;
use super::super::client::godec::{Dec, GoJson, unmarshal};
use super::super::client::{Client, Ctx};
use super::state::{ACCOUNT_STATE_FILE, ENTITLEMENT_TOKEN_FILE, LocalAccountState};
use super::wallsleep::{WallWait, go_duration, wait_until_wall, wall_sub};
use super::{seams, status::valid_push_gateway_url};
use crate::runtime::{StopSignal, options::LogSink};

/// `defaultEntitlementRefreshMinBackoff`.
pub const REFRESH_MIN_BACKOFF: Duration = Duration::from_secs(10);
/// `defaultEntitlementRefreshMaxBackoff`.
pub const REFRESH_MAX_BACKOFF: Duration = Duration::from_secs(300);
/// `defaultEntitlementRefreshLead`.
pub const REFRESH_LEAD: Duration = Duration::from_secs(300);
/// `entitlementRefreshRequestTimeout`.
pub const REFRESH_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// What Go's `d.mu` guards for the account: `localAcct` and the counts cache.
#[derive(Debug, Default)]
pub(crate) struct Inner {
    pub local_acct: Option<LocalAccountState>,
    pub count_account_id: String,
    pub active_hosts: Option<i64>,
    pub active_phones: Option<i64>,
    pub counts_tried: String,
}

impl Inner {
    /// `clearEntitlementCountsLocked`.
    pub fn clear_counts(&mut self) {
        self.count_account_id.clear();
        self.active_hosts = None;
        self.active_phones = None;
        self.counts_tried.clear();
    }

    /// The trimmed entitlement held, "" for none.
    pub fn token(&self) -> String {
        self.local_acct
            .as_ref()
            .map(LocalAccountState::entitlement)
            .unwrap_or_default()
    }
}

/// The entitlement the uplinks present (P2-C's [`crate::links::Entitlement`]), with the account state it is part of.
#[derive(Default)]
pub struct EntitlementCell {
    inner: Mutex<Inner>,
    /// `entRefreshCh`.
    pub(crate) refresh: Notify,
    /// `entAuthRejectedCh`.
    pub(crate) rejected: Notify,
    /// `entRefreshPokes`.
    pokes: AtomicU64,
    log: OnceLock<LogSink>,
}

impl std::fmt::Debug for EntitlementCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EntitlementCell")
            .field("pokes", &self.pokes.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl EntitlementCell {
    /// Runs `f` under the lock (Go's `d.mu`); never held across an `.await`.
    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        f(&mut self.inner.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// `entitlementToken`.
    pub(crate) fn current_token(&self) -> String {
        self.with(|i| i.token())
    }

    pub(crate) fn set_log(&self, log: LogSink) {
        let _ = self.log.set(log);
    }

    /// `pokeEntitlementRefresh`.
    pub(crate) fn poke(&self) {
        self.pokes.fetch_add(1, Ordering::SeqCst);
        self.refresh.notify_one();
    }

    /// How many pokes so far (tests).
    #[allow(dead_code)] // reason: read by the integrator's tests through the lane
    pub fn pokes(&self) -> u64 {
        self.pokes.load(Ordering::SeqCst)
    }
}

impl crate::links::Entitlement for EntitlementCell {
    fn token(&self) -> String {
        self.current_token()
    }

    /// `onUplinkAuthRejected`.
    fn rejected(&self, status: u16) {
        if let Some(log) = self.log.get() {
            log(&format!(
                "uplink rejected with HTTP {status}; scheduling entitlement refresh"
            ));
        }
        self.rejected.notify_one();
    }
}

/// `base64.RawURLEncoding.DecodeString` (Go skips CR and LF and accepts non-zero trailing bits).
fn raw_url_decode(s: &str) -> Option<Vec<u8>> {
    const ENGINE: GeneralPurpose = GeneralPurpose::new(
        &base64::alphabet::URL_SAFE,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::RequireNone),
    );
    let clean: String = s.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    ENGINE.decode(clean).ok()
}

/// The JWT's payload bytes, or none (not three parts, bad base64, empty).
fn jwt_payload(raw: &str) -> Option<Zeroizing<Vec<u8>>> {
    let tok = raw.trim();
    let parts: Vec<&str> = tok.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    raw_url_decode(parts[1])
        .filter(|b| !b.is_empty())
        .map(Zeroizing::new)
}

/// `entitlementTiming`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntitlementTiming {
    pub iat_sec: i64,
    pub exp_sec: i64,
    pub relay_allowed: bool,
    pub has_relay_flag: bool,
    pub ok: bool,
}

#[derive(Default)]
struct TimingClaims {
    iat: i64,
    exp: i64,
    relay_allowed: Option<bool>,
}

impl GoJson for TimingClaims {
    const NAME: &'static str = "";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["iat", "exp", "relayAllowed"]);
        d.int(&f, "iat", "int64", &mut self.iat);
        d.int(&f, "exp", "int64", &mut self.exp);
        d.opt_bool(&f, "relayAllowed", &mut self.relay_allowed);
    }
}

/// `decodeEntitlementTiming`: the non-secret timing and `relayAllowed` claims of the JWT.
pub fn decode_entitlement_timing(raw_jwt: &str) -> EntitlementTiming {
    let Some(payload) = jwt_payload(raw_jwt) else {
        return EntitlementTiming::default();
    };
    let (claims, r) = unmarshal::<TimingClaims>(&payload);
    if r.is_err() {
        return EntitlementTiming::default();
    }
    EntitlementTiming {
        iat_sec: claims.iat,
        exp_sec: claims.exp,
        relay_allowed: claims.relay_allowed.unwrap_or(false),
        has_relay_flag: claims.relay_allowed.is_some(),
        ok: claims.exp > 0 || claims.relay_allowed.is_some(),
    }
}

/// `entitlementAllowsRelay`.
pub fn entitlement_allows_relay(raw_jwt: &str) -> bool {
    let t = decode_entitlement_timing(raw_jwt);
    t.ok && t.has_relay_flag && t.relay_allowed
}

/// `EntitlementRefusesRelay`: the claims turn relaying off (a token whose claims do not say is not judged).
pub fn entitlement_refuses_relay(raw_jwt: &str) -> bool {
    let t = decode_entitlement_timing(raw_jwt);
    t.has_relay_flag && !t.relay_allowed
}

#[derive(Default)]
struct EarlyClaims {
    tier: String,
    relay_allowed: Option<bool>,
    status: String,
    hosts_used: Option<i64>,
    max_hosts: i64,
    phones_used: Option<i64>,
    max_phones: i64,
    cap_bytes: u64,
    monthly_cap_bytes: u64,
}

impl GoJson for EarlyClaims {
    const NAME: &'static str = "";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "tier",
                "relayAllowed",
                "status",
                "hostsUsed",
                "maxHosts",
                "phonesUsed",
                "maxPhones",
                "capBytes",
                "monthlyCapBytes",
            ],
        );
        d.string(&f, "tier", &mut self.tier);
        d.opt_bool(&f, "relayAllowed", &mut self.relay_allowed);
        d.string(&f, "status", &mut self.status);
        d.opt_int(&f, "hostsUsed", &mut self.hosts_used);
        d.int(&f, "maxHosts", "int", &mut self.max_hosts);
        d.opt_int(&f, "phonesUsed", &mut self.phones_used);
        d.int(&f, "maxPhones", "int", &mut self.max_phones);
        d.uint(&f, "capBytes", &mut self.cap_bytes);
        d.uint(&f, "monthlyCapBytes", &mut self.monthly_cap_bytes);
    }
}

/// `strings.ToLower`: Unicode simple lower-casing, one rune for one rune.
pub(crate) fn go_to_lower(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '\u{130}' {
                return 'i';
            }
            let mut low = c.to_lowercase();
            match (low.next(), low.next()) {
                (Some(l), None) => l,
                _ => c,
            }
        })
        .collect()
}

/// `decodeEntitlementEarlyAccess`: the tier and relay quota the JWT's claims carry, with the tier defaults; never the
/// token.
pub fn decode_entitlement_early_access(raw_jwt: &str) -> Option<AccountEarlyAccess> {
    if raw_jwt.trim().is_empty() {
        return None;
    }
    let payload = jwt_payload(raw_jwt)?;
    let (c, r) = unmarshal::<EarlyClaims>(&payload);
    r.ok()?;
    if c.tier.is_empty()
        && c.relay_allowed.is_none()
        && c.cap_bytes == 0
        && c.monthly_cap_bytes == 0
    {
        return None;
    }
    let mut tier = go_to_lower(c.tier.trim());
    let mut relay_allowed = match c.relay_allowed {
        Some(b) => b,
        None => tier != "waitlist",
    };
    if tier.is_empty() {
        tier = if relay_allowed { "free" } else { "waitlist" }.to_owned();
    }
    let mut status = c.status.trim().to_owned();
    if !relay_allowed || tier == "waitlist" {
        status = "waitlist".into();
        relay_allowed = false;
    } else if status.is_empty() || status == "early_access" || status == "earlyAccess" {
        status = "earlyAccess".into();
    }
    let (mut max_hosts, mut max_phones) = (c.max_hosts, c.max_phones);
    let mut cap = if c.monthly_cap_bytes == 0 {
        c.cap_bytes
    } else {
        c.monthly_cap_bytes
    };
    if relay_allowed {
        let (hosts, phones, bytes) = match tier.as_str() {
            "ultra" => (100, 0, 0),
            "pro" => (15, 5, 1_073_741_824_000),
            "free" => (3, 2, 214_748_364_800),
            _ => (0, 0, 0),
        };
        if max_hosts == 0 {
            max_hosts = hosts;
        }
        if max_phones == 0 {
            max_phones = phones;
        }
        if cap == 0 {
            cap = bytes;
        }
    }
    Some(AccountEarlyAccess {
        status,
        relay_allowed,
        tier,
        hosts_used: c.hosts_used,
        max_hosts,
        phones_used: c.phones_used,
        max_phones,
        allow_proxy: false,
        monthly_cap_bytes: cap,
    })
}

fn unix_secs(t: SystemTime) -> i128 {
    wall_sub(t, UNIX_EPOCH)
}

/// `computeEntitlementRefreshDelay`: how long until the refresh is due (`exp` minus a lead of
/// `min(default_lead, ttl/3)`), or that it is due now (no usable claims, relaying refused, or the time passed).
pub fn compute_entitlement_refresh_delay(
    now: SystemTime,
    tok: &str,
    default_lead: Duration,
) -> (Duration, bool) {
    let t = decode_entitlement_timing(tok);
    if !t.ok || (t.has_relay_flag && !t.relay_allowed) {
        return (Duration::ZERO, true);
    }
    if t.exp_sec <= 0 {
        return (Duration::ZERO, false);
    }
    const SEC: i128 = 1_000_000_000;
    let mut lead = default_lead.as_nanos() as i128;
    if t.iat_sec > 0 && t.exp_sec > t.iat_sec {
        let ttl = i128::from(t.exp_sec - t.iat_sec) * SEC;
        let third = ttl / 3;
        if third < lead {
            lead = third;
        }
    }
    let refresh_at = i128::from(t.exp_sec) * SEC - lead;
    let remaining = refresh_at - unix_secs(now);
    if remaining <= 0 {
        return (Duration::ZERO, true);
    }
    (
        Duration::from_nanos(u64::try_from(remaining).unwrap_or(u64::MAX)),
        false,
    )
}

impl Account {
    /// `cacheEntitlementCounts`: records an answer's host and phone counts for the still-current account only.
    pub fn cache_entitlement_counts(
        &self,
        account_id: &str,
        hosts: Option<i64>,
        phones: Option<i64>,
    ) {
        if account_id.is_empty() || (hosts.is_none() && phones.is_none()) {
            return;
        }
        let _save = self.acct_save();
        if self.is_account_deleting() || self.is_signed_out_marker() {
            return;
        }
        let view = self.core.view();
        self.local.cell.with(|i| {
            if !matches_bound_or_local_account(i, &view, account_id) {
                return;
            }
            if i.count_account_id != account_id {
                i.clear_counts();
                account_id.clone_into(&mut i.count_account_id);
            }
            if hosts.is_some() {
                i.active_hosts = hosts;
            }
            if phones.is_some() {
                i.active_phones = phones;
            }
        });
    }

    /// `entitlementCountsWanted`.
    pub(crate) fn entitlement_counts_wanted(&self, account_id: &str) -> bool {
        self.local.cell.with(|i| {
            !account_id.is_empty()
                && i.count_account_id != account_id
                && i.counts_tried != account_id
        })
    }

    /// `markEntitlementCountsTried`.
    pub(crate) fn mark_entitlement_counts_tried(&self, account_id: &str) {
        self.local
            .cell
            .with(|i| account_id.clone_into(&mut i.counts_tried));
    }

    /// `pokeEntitlementRefresh`.
    pub fn poke_entitlement_refresh(&self) {
        self.local.cell.poke();
    }

    /// `entitlementRefreshBackoffs`.
    pub(crate) fn entitlement_refresh_backoffs(&self) -> (Duration, Duration) {
        let o = &self.opts.local;
        let lo = if o.refresh_min_backoff.is_zero() {
            REFRESH_MIN_BACKOFF
        } else {
            o.refresh_min_backoff
        };
        let hi = if o.refresh_max_backoff.is_zero() {
            REFRESH_MAX_BACKOFF
        } else {
            o.refresh_max_backoff
        };
        (lo, hi.max(lo))
    }

    /// `entitlementRefreshLead`.
    pub(crate) fn entitlement_refresh_lead(&self) -> Duration {
        let l = self.opts.local.refresh_lead;
        if l.is_zero() { REFRESH_LEAD } else { l }
    }

    /// `entitlementRefreshTarget`: the account, login URL and current token to refresh, or none while signed out,
    /// deleting, held or not set up.
    pub(crate) fn entitlement_refresh_target(&self) -> Option<(String, String, String)> {
        if self.is_account_deleting() || self.deletion_holds() || self.is_signed_out_marker() {
            return None;
        }
        if self.core.view().mesh_id.is_empty() {
            return None;
        }
        let st = self.account_status();
        if !st.bound && st.account_id.is_empty() {
            return None;
        }
        let account_id = st.account_id.trim().to_owned();
        if account_id.is_empty() {
            return None;
        }
        let mut login_url = st.login_url.trim().to_owned();
        if login_url.is_empty() {
            login_url = super::status::login_env(self.core.channel())
                .trim()
                .to_owned();
        }
        if login_url.is_empty() {
            return None;
        }
        let login_url = valid_push_gateway_url(&login_url).ok()?;
        Some((account_id, login_url, self.entitlement_token()))
    }

    /// `applyRefreshedEntitlement`: installs a fresh token iff this node is still signed into `account_id` and not
    /// deleting, writing `entitlement.token` before the token shows in memory.
    pub(crate) fn apply_refreshed_entitlement(
        &self,
        account_id: &str,
        login_url: &str,
        token: &str,
    ) -> bool {
        let token = token.trim();
        if token.is_empty() || self.is_account_deleting() || self.is_signed_out_marker() {
            return false;
        }
        let prev_tok;
        let snapshot;
        {
            let _save = self.acct_save();
            let view = self.core.view();
            let prev = self.local.cell.with(|i| {
                if self.is_signed_out_marker()
                    || !matches_bound_or_local_account(i, &view, account_id)
                {
                    return None;
                }
                Some(i.token())
            });
            let Some(prev) = prev else {
                return false;
            };
            if prev == token {
                return false;
            }
            prev_tok = prev;
            if let Err(e) = self.persist_entitlement_token(token.as_bytes()) {
                self.core.log(&format!("{ENTITLEMENT_TOKEN_FILE}: {e}"));
            }
            let snap = self.local.cell.with(|i| {
                if self.is_signed_out_marker()
                    || !matches_bound_or_local_account(i, &view, account_id)
                {
                    return None;
                }
                let st = i.local_acct.get_or_insert_with(|| LocalAccountState {
                    account_id: account_id.to_owned(),
                    login_url: login_url.to_owned(),
                    mesh_vouched: true,
                    ..LocalAccountState::default()
                });
                if st.account_id.is_empty() && st.provider.is_empty() {
                    account_id.clone_into(&mut st.account_id);
                    login_url.clone_into(&mut st.login_url);
                    st.mesh_vouched = true;
                }
                st.entitlement_raw = Zeroizing::new(token.as_bytes().to_vec());
                Some(st.without_secret())
            });
            let Some(snap) = snap else {
                return false;
            };
            if snap.mesh_vouched
                && let Err(e) = self.persist_local_account_state(Some(&snap))
            {
                self.core.log(&format!("{ACCOUNT_STATE_FILE}: {e}"));
            }
            snapshot = snap;
        }
        drop(snapshot);
        let (prev_allows, next_allows) = (
            entitlement_allows_relay(&prev_tok),
            entitlement_allows_relay(token),
        );
        if prev_allows && next_allows {
            // The routine renewal: every relay moves to the new token one at a time, make-before-break.
            self.reconcile_account_uplinks(false);
            if let Some(links) = self.hooks.links() {
                links.renew_uplinks();
            }
        } else if prev_allows || next_allows {
            self.reconcile_account_uplinks(true);
        }
        true
    }

    /// `entitlementRefreshLoop`: refreshes before expiry (`exp` minus 5 min or a third of the lifetime) and heals a
    /// relay-refused or rejected (401/403) token with the node's proof, backing off between attempts.
    pub(crate) async fn entitlement_refresh_loop(self: Arc<Self>, mut stop: StopSignal) {
        let (min_backoff, max_backoff) = self.entitlement_refresh_backoffs();
        let mut backoff = min_backoff;
        let mut last_attempt: Option<SystemTime> = None;
        let cell = Arc::clone(&self.local.cell);
        let now = Arc::clone(&self.core.settings().now);
        let slice = self.opts.local.wall_sleep_slice;
        loop {
            let Some((account_id, _, current)) = self.entitlement_refresh_target() else {
                backoff = min_backoff;
                tokio::select! {
                    _ = stop.stopped() => return,
                    () = cell.refresh.notified() => {}
                    () = cell.rejected.notified() => {}
                }
                continue;
            };
            let (delay, mut needs_now) =
                compute_entitlement_refresh_delay(now(), &current, self.entitlement_refresh_lead());
            drop(current);
            if !needs_now && self.entitlement_counts_wanted(&account_id) {
                needs_now = true;
            }
            if !needs_now {
                if delay.is_zero() {
                    tokio::select! {
                        _ = stop.stopped() => return,
                        () = cell.refresh.notified() => continue,
                        () = cell.rejected.notified() => {}
                    }
                } else {
                    let w = wait_until_wall(
                        &mut stop,
                        delay,
                        slice,
                        &*now,
                        Some(&cell.refresh),
                        Some(&cell.rejected),
                    );
                    match w.await {
                        WallWait::Stopped => return,
                        WallWait::First => continue,
                        _ => {}
                    }
                }
            }
            if let Some(last) = last_attempt {
                let wait = backoff.as_nanos() as i128 - wall_sub(now(), last);
                if wait > 0 {
                    let wait = Duration::from_nanos(u64::try_from(wait).unwrap_or(u64::MAX));
                    match wait_until_wall(&mut stop, wait, slice, &*now, Some(&cell.refresh), None)
                        .await
                    {
                        WallWait::Stopped => return,
                        WallWait::First => {
                            backoff = min_backoff;
                            last_attempt = None;
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            let Some((account_id, login_url, _)) = self.entitlement_refresh_target() else {
                continue;
            };
            last_attempt = Some(now());
            self.mark_entitlement_counts_tried(&account_id);
            let ctx = Ctx::background().with_timeout(REFRESH_REQUEST_TIMEOUT);
            let client = Client::new(&login_url);
            let res = tokio::select! {
                _ = stop.stopped() => return,
                r = client.refresh_entitlement(&ctx, Some(&self.id), &account_id, now()) => r,
            };
            if let Some(cb) = &self.opts.local.on_entitlement_refresh {
                (cb.0)(res.as_ref().err().map(ToString::to_string));
            }
            let res = match res {
                Ok(r) => r,
                Err(e) => {
                    self.core.log(&format!(
                        "entitlement refresh failed (retry in {}): {e}",
                        go_duration(backoff)
                    ));
                    backoff = (backoff * 2).min(max_backoff);
                    continue;
                }
            };
            backoff = if entitlement_allows_relay(&res.entitlement) {
                min_backoff
            } else {
                (backoff * 2).min(max_backoff)
            };
            self.cache_entitlement_counts(&account_id, res.active_hosts, res.active_phones);
            if self.apply_refreshed_entitlement(&account_id, &login_url, &res.entitlement) {
                self.core
                    .log("entitlement refreshed via /v1/entitlement/refresh");
            }
            seams::poke_vouch(&self);
        }
    }
}

/// `matchesBoundOrLocalAccountLocked`.
pub(crate) fn matches_bound_or_local_account(
    i: &Inner,
    view: &goat2_pen_proto::mesh::view::View,
    account_id: &str,
) -> bool {
    if let Some(st) = &i.local_acct {
        return st.account_id.is_empty() || st.account_id == account_id;
    }
    match &view.account {
        None => false,
        Some(a) if !a.account_id.is_empty() => a.account_id == account_id,
        Some(a) => a.sub == account_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    fn jwt(claims: &str) -> String {
        format!(
            "eyJhbGciOiJFZERTQSJ9.{}.sig",
            URL_SAFE_NO_PAD.encode(claims)
        )
    }

    #[test]
    fn timing_and_relay_judgement() {
        let t = decode_entitlement_timing(&jwt(r#"{"iat":100,"exp":1900,"relayAllowed":true}"#));
        assert_eq!(
            (
                t.iat_sec,
                t.exp_sec,
                t.relay_allowed,
                t.has_relay_flag,
                t.ok
            ),
            (100, 1900, true, true, true)
        );
        assert!(entitlement_allows_relay(&jwt(r#"{"relayAllowed":true}"#)));
        assert!(!entitlement_allows_relay(&jwt(r#"{"exp":5}"#)));
        assert!(entitlement_refuses_relay(&jwt(r#"{"relayAllowed":false}"#)));
        assert!(!entitlement_refuses_relay(&jwt(r#"{"exp":5}"#)));
        assert!(!entitlement_refuses_relay("opaque"));
        // A type error anywhere drops every claim, as Go's Unmarshal error does.
        assert_eq!(
            decode_entitlement_timing(&jwt(r#"{"exp":"x","relayAllowed":false}"#)),
            EntitlementTiming::default()
        );
        assert_eq!(
            decode_entitlement_timing("a.b"),
            EntitlementTiming::default()
        );
        assert_eq!(
            decode_entitlement_timing("a.!!.c"),
            EntitlementTiming::default()
        );
    }

    /// The refresh delay table (entitlement_refresh.go:201-226).
    #[test]
    fn refresh_delay_table() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let lead = Duration::from_secs(300);
        let at = |s: u64| UNIX_EPOCH + Duration::from_secs(s);
        let _ = at;
        let cases: &[(&str, Duration, bool)] = &[
            // no claims: now
            (r#"{}"#, Duration::ZERO, true),
            // relaying refused: now
            (
                r#"{"relayAllowed":false,"exp":2000000}"#,
                Duration::ZERO,
                true,
            ),
            // relay allowed, no exp: wait for a poke
            (r#"{"relayAllowed":true}"#, Duration::ZERO, false),
            // 30 min token issued now: lead 5 min (a third would be 10 min)
            (
                r#"{"iat":1000000,"exp":1001800}"#,
                Duration::from_secs(1500),
                false,
            ),
            // 6 min token: lead is a third, 2 min
            (
                r#"{"iat":1000000,"exp":1000360}"#,
                Duration::from_secs(240),
                false,
            ),
            // no iat: the default lead
            (r#"{"exp":1000600}"#, Duration::from_secs(300), false),
            // inside the lead: now
            (r#"{"iat":999000,"exp":1000200}"#, Duration::ZERO, true),
            // expired: now
            (
                r#"{"exp":999999,"relayAllowed":true}"#,
                Duration::ZERO,
                true,
            ),
            // iat after exp: default lead
            (
                r#"{"iat":2000000,"exp":1000400}"#,
                Duration::from_secs(100),
                false,
            ),
        ];
        for (claims, delay, needs) in cases {
            assert_eq!(
                compute_entitlement_refresh_delay(now, &jwt(claims), lead),
                (*delay, *needs),
                "{claims}"
            );
        }
        assert_eq!(
            compute_entitlement_refresh_delay(now, "", lead),
            (Duration::ZERO, true)
        );
    }

    /// account_test.go:1016-1044.
    #[test]
    fn early_access_decodes_tiers_without_the_token() {
        let ea = decode_entitlement_early_access("eyJhbGciOiJFZERTQSJ9.eyJ0aWVyIjoidWx0cmEiLCJyZWxheUFsbG93ZWQiOnRydWUsImNhcEJ5dGVzIjowLCJhbGxvd1Byb3h5Ijp0cnVlfQ.secret_sig_never_expose").unwrap();
        assert_eq!(
            (
                ea.tier.as_str(),
                ea.relay_allowed,
                ea.status.as_str(),
                ea.allow_proxy,
                ea.monthly_cap_bytes,
                ea.max_hosts
            ),
            ("ultra", true, "earlyAccess", false, 0, 100)
        );
        let pro = decode_entitlement_early_access(
            "eyJhbGciOiJFZERTQSJ9.eyJ0aWVyIjoicHJvIiwicmVsYXlBbGxvd2VkIjp0cnVlfQ.sig",
        )
        .unwrap();
        assert_eq!(
            (pro.max_hosts, pro.max_phones, pro.monthly_cap_bytes),
            (15, 5, 1_073_741_824_000)
        );
        let free = decode_entitlement_early_access(
            "eyJhbGciOiJFZERTQSJ9.eyJ0aWVyIjoiZnJlZSIsInJlbGF5QWxsb3dlZCI6dHJ1ZX0.sig",
        )
        .unwrap();
        assert_eq!(
            (free.max_hosts, free.max_phones, free.monthly_cap_bytes),
            (3, 2, 214_748_364_800)
        );
        let wl = decode_entitlement_early_access(
            "eyJhbGciOiJFZERTQSJ9.eyJ0aWVyIjoid2FpdGxpc3QiLCJyZWxheUFsbG93ZWQiOmZhbHNlfQ.sig",
        )
        .unwrap();
        assert_eq!(
            (wl.status.as_str(), wl.tier.as_str(), wl.relay_allowed),
            ("waitlist", "waitlist", false)
        );
        let raw =
            String::from_utf8(goat2_pen_proto::control::goencode::marshal(&ea).unwrap()).unwrap();
        assert_eq!(
            raw,
            r#"{"status":"earlyAccess","relayAllowed":true,"tier":"ultra","maxHosts":100,"allowProxy":false}"#
        );
        assert!(decode_entitlement_early_access(&jwt(r#"{"exp":5}"#)).is_none());
        let counted = decode_entitlement_early_access(&jwt(
            r#"{"tier":" PRO ","hostsUsed":2,"monthlyCapBytes":7,"capBytes":9}"#,
        ))
        .unwrap();
        assert_eq!(
            (
                counted.tier.as_str(),
                counted.hosts_used,
                counted.monthly_cap_bytes
            ),
            ("pro", Some(2), 7)
        );
        let none_tier = decode_entitlement_early_access(&jwt(r#"{"capBytes":9}"#)).unwrap();
        assert_eq!(
            (none_tier.tier.as_str(), none_tier.status.as_str()),
            ("free", "earlyAccess")
        );
    }
}
