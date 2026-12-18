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
use std::time::{Duration, SystemTime};

use tokio::sync::Notify;
use tokio::sync::watch;
use zeroize::Zeroizing;

use super::super::Account;
use super::super::client::{Client, Ctx};
use super::claims::{compute_entitlement_refresh_delay, entitlement_allows_relay};
use super::state::{ACCOUNT_STATE_FILE, ENTITLEMENT_TOKEN_FILE, LocalAccountState};
use super::status::valid_push_gateway_url;
use super::wallsleep::{WallWait, go_duration, wait_until_wall, wall_sub};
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
    #[cfg(test)]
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

    /// The account half of `viewChanged` (daemon.go:1327-1339): a lost binding (`old` bound, `new` not) signs this
    /// node out (`AccountLogout`), a revoked member's flights are forgotten, and the entitlement refresh is poked (a
    /// newly bound view gives it an account to refresh). Runs in view order, after the view lock is released.
    /// `signins` is [`Account::signin_generation`] read before `new` was: a sign-in after that view wins over its
    /// logout (checked under `acct_save`).
    pub(crate) async fn account_view_changed(
        &self,
        old: &goat2_pen_proto::mesh::view::View,
        new: &goat2_pen_proto::mesh::view::View,
        signins: u64,
    ) {
        if old.account.is_some() && new.account.is_none() {
            let ctx = Ctx::background();
            if let (Err(e), _) = self.account_logout_if_unbound(&ctx, signins).await {
                self.core.log(&format!("clear unbound account: {e}"));
            }
        }
        self.forget_revoked(old, new);
        self.poke_entitlement_refresh();
    }

    /// The sign-ins applied so far (read before a view, for [`Account::account_view_changed`]).
    pub(crate) fn signin_generation(&self) -> u64 {
        self.local.signin_gen.load(Ordering::SeqCst)
    }

    /// Counts a sign-in; the caller holds `acct_save`.
    pub(crate) fn note_signin_locked(&self) {
        self.local.signin_gen.fetch_add(1, Ordering::SeqCst);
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
            self.poke_vouch();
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

/// Pokes the entitlement refresh on every wake from sleep `wakes` counts (Links' wake loop, wake.go:36); without
/// links there are no wakes to follow.
pub(crate) async fn poke_on_wakes(
    acct: Arc<Account>,
    wakes: Option<watch::Receiver<u64>>,
    mut stop: StopSignal,
) {
    let Some(mut wakes) = wakes else {
        return;
    };
    loop {
        tokio::select! {
            _ = stop.stopped() => return,
            r = wakes.changed() => {
                if r.is_err() {
                    return;
                }
                acct.poke_entitlement_refresh();
            }
        }
    }
}
