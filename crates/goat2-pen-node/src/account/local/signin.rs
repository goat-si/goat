//! Every sign-in on this node: the account binding this node made, a new entitlement and a new local account state.
//! Each runs under `acct_save`, clears `account-signed-out`, ends a pending sign-out request, lifts the deletion
//! hold, reconciles the uplinks and pokes the entitlement refresh.
//!
//! Ports `pen/internal/daemon/account.go:832-889` (`syncLocalAccountFromBinding`), `1053-1081`
//! (`SetEntitlementToken`) and `1083-1188` (`SetLocalAccountState`, `setLocalAccountState`,
//! `setLocalAccountStateGuarded`).
//!
//! Owner: lane P2-G (account), part `local`.

use std::fmt;

use goat2_pen_proto::mesh::record::Account as Binding;
use zeroize::Zeroizing;

use super::super::Account;
use super::super::client::{Ctx, Sentinel};
use super::state::{ACCOUNT_STATE_FILE, ENTITLEMENT_TOKEN_FILE, LocalAccountState, trim_bytes};

/// `errLoginFlightForgotten` (`login_flight.go:48`).
pub const ERR_LOGIN_FLIGHT_FORGOTTEN: &str = "login cancelled by sign-out or account deletion";

/// Why [`Account::set_local_account_state_guarded`] refused a sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetStateError {
    /// The login flight's context ended (a sign-out or deletion forgot it).
    FlightForgotten,
    /// An account deletion runs (`login.ErrAccountDeleting`).
    AccountDeleting,
    /// The caller's guard refused.
    Guard(String),
}

impl fmt::Display for SetStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetStateError::FlightForgotten => f.write_str(ERR_LOGIN_FLIGHT_FORGOTTEN),
            SetStateError::AccountDeleting => Sentinel::AccountDeleting.fmt(f),
            SetStateError::Guard(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for SetStateError {}

/// A guard run under `acct_save` before a sign-in applies.
pub type StateGuard<'a> = &'a (dyn Fn() -> Result<(), String> + Sync);

/// Whether the caller's context has ended, read under `acct_save` (Go's `ctx.Err() != nil` at that point): a live
/// check, so a cancellation that lands while the write waits for the lock still refuses it.
pub type Ended<'a> = &'a (dyn Fn() -> bool + Sync);

impl Account {
    fn log_err(&self, file: &str, r: Result<(), String>) {
        if let Err(e) = r {
            self.core.log(&format!("{file}: {e}"));
        }
    }

    /// `syncLocalAccountFromBinding`: this node's own account bind is a sign-in. A switch to another account drops the
    /// counts, the vouch journal and the old account's entitlement.
    pub fn sync_local_account_from_binding(&self, acct: Option<&Binding>) {
        let Some(acct) = acct else {
            return;
        };
        let (switched, had_ent) = {
            let _save = self.acct_save();
            self.note_signin_locked();
            let (snapshot, switched, had_ent) = self.local.cell.with(|i| {
                let (prev_id, had_ent) = i
                    .local_acct
                    .as_ref()
                    .map(|st| {
                        (
                            st.account_id.clone(),
                            !trim_bytes(&st.entitlement_raw).is_empty(),
                        )
                    })
                    .unwrap_or_default();
                let mut next = i.local_acct.clone().unwrap_or_default();
                let resolved = if acct.account_id.is_empty() {
                    &acct.sub
                } else {
                    &acct.account_id
                };
                let switched = !prev_id.is_empty() && !resolved.is_empty() && prev_id != *resolved;
                if switched {
                    i.clear_counts();
                }
                if switched && had_ent {
                    next.entitlement_raw = Zeroizing::new(Vec::new());
                }
                if !acct.account_id.is_empty() {
                    next.account_id.clone_from(&acct.account_id);
                } else if next.account_id.is_empty() {
                    next.account_id.clone_from(&acct.sub);
                }
                if !acct.login_url.is_empty() {
                    next.login_url.clone_from(&acct.login_url);
                }
                if !acct.provider.is_empty() {
                    next.provider.clone_from(&acct.provider);
                }
                let snapshot = next.without_secret();
                i.local_acct = Some(next);
                (snapshot, switched, had_ent)
            });
            if switched {
                self.clear_vouches_locked();
            }
            self.log_err(
                ACCOUNT_STATE_FILE,
                self.persist_local_account_state(Some(&snapshot)),
            );
            if switched && had_ent {
                self.log_err(ENTITLEMENT_TOKEN_FILE, self.persist_entitlement_token(b""));
            }
            self.set_signed_out_marker(false);
            self.sign_in_ends_request_locked();
            (switched, had_ent)
        };
        self.lift_deletion_hold(); // this node's own bind: a sign-in
        self.reconcile_account_uplinks(switched && had_ent);
    }

    /// `SetEntitlementToken`: replaces the entitlement JWT (wiping the old bytes), writes or removes
    /// `entitlement.token` (0600) and reconciles or redials the uplinks so the new header takes effect.
    pub fn set_entitlement_token(&self, token: &str) {
        let token = token.trim();
        let prev_tok = {
            let _save = self.acct_save();
            if !token.is_empty() {
                self.note_signin_locked();
            }
            let prev = self.local.cell.with(|i| match &mut i.local_acct {
                Some(st) => {
                    let prev = st.entitlement();
                    st.entitlement_raw = Zeroizing::new(token.as_bytes().to_vec());
                    prev
                }
                None => {
                    if !token.is_empty() {
                        i.local_acct = Some(LocalAccountState {
                            entitlement_raw: Zeroizing::new(token.as_bytes().to_vec()),
                            ..LocalAccountState::default()
                        });
                    }
                    String::new()
                }
            });
            self.log_err(
                ENTITLEMENT_TOKEN_FILE,
                self.persist_entitlement_token(token.as_bytes()),
            );
            if !token.is_empty() {
                self.set_signed_out_marker(false);
            }
            self.sign_in_ends_request_locked();
            prev
        };
        // A non-empty entitlement is a sign-in (coordinator 2026-12-04); an empty one lifts nothing.
        self.lift_deletion_hold();
        self.reconcile_account_uplinks(prev_tok != token);
        self.poke_entitlement_refresh();
    }

    /// `SetLocalAccountState`: [`Account::set_local_account_state`] with no context.
    pub fn set_local_account_state_now(&self, st: Option<LocalAccountState>) {
        let _ = self.set_local_account_state(None, st);
    }

    /// `setLocalAccountState`.
    pub fn set_local_account_state(
        &self,
        ctx: Option<&Ctx>,
        st: Option<LocalAccountState>,
    ) -> Result<(), SetStateError> {
        self.set_local_account_state_guarded(ctx, st, None)
    }

    /// `setLocalAccountStateGuarded`: replaces the local account state under `acct_save`. A sign-in (`Some`) whose
    /// `ctx` ended, made while a deletion runs, or refused by `guard` changes nothing. A state that omits the
    /// entitlement keeps the one held for the same account (or when no account id was held), and one that omits the
    /// push devices keeps those of the same account.
    pub fn set_local_account_state_guarded(
        &self,
        ctx: Option<&Ctx>,
        st: Option<LocalAccountState>,
        guard: Option<StateGuard<'_>>,
    ) -> Result<(), SetStateError> {
        let ended = || ctx.is_some_and(|c| c.err().is_some());
        self.set_local_account_state_checked(&ended, st, guard)
    }

    /// [`Account::set_local_account_state_guarded`] with the caller's own live cancellation check `ended` (the joiner
    /// passes its flight's `Cancel`), read after `acct_save` is taken.
    pub fn set_local_account_state_checked(
        &self,
        ended: Ended<'_>,
        st: Option<LocalAccountState>,
        guard: Option<StateGuard<'_>>,
    ) -> Result<(), SetStateError> {
        let (prev_tok, next_tok) = {
            let _save = self.acct_save();
            if st.is_some() {
                if ended() {
                    return Err(SetStateError::FlightForgotten);
                }
                if self.is_account_deleting() {
                    return Err(SetStateError::AccountDeleting);
                }
                if let Some(g) = guard {
                    g().map_err(SetStateError::Guard)?;
                }
            }
            let signs_in = st.as_ref().is_some_and(|s| {
                !s.account_id.trim().is_empty() || !trim_bytes(&s.entitlement_raw).is_empty()
            });
            if st.is_some() {
                self.note_signin_locked();
            }
            let (clear_vouches, prev_tok, next_tok, snapshot) = self.local.cell.with(|i| {
                let new_id = st.as_ref().map(|s| s.account_id.as_str());
                let clear_vouches = st.is_none()
                    || i.local_acct.as_ref().is_some_and(|p| {
                        !p.account_id.is_empty() && Some(p.account_id.as_str()) != new_id
                    });
                if st.is_none()
                    || (!i.count_account_id.is_empty()
                        && Some(i.count_account_id.as_str()) != new_id)
                {
                    i.clear_counts();
                }
                let mut prev_tok = String::new();
                let mut kept_ent = None;
                let mut kept_push = None;
                if let Some(prev) = &i.local_acct {
                    prev_tok = prev.entitlement();
                    if let Some(s) = &st {
                        let prev_has = !trim_bytes(&prev.entitlement_raw).is_empty();
                        if trim_bytes(&s.entitlement_raw).is_empty()
                            && prev_has
                            && (prev.account_id.is_empty() || prev.account_id == s.account_id)
                        {
                            kept_ent = Some(prev.entitlement_raw.clone());
                        }
                        if s.push_device_ids.is_empty()
                            && !prev.push_device_ids.is_empty()
                            && !prev.account_id.is_empty()
                            && prev.account_id == s.account_id
                        {
                            kept_push = Some(prev.push_device_ids.clone());
                        }
                    }
                }
                let (next_tok, snapshot) = match st {
                    None => {
                        i.local_acct = None;
                        (String::new(), None)
                    }
                    Some(mut next) => {
                        if let Some(e) = kept_ent {
                            next.entitlement_raw = e;
                        }
                        if let Some(p) = kept_push {
                            next.push_device_ids = p;
                        }
                        let tok = next.entitlement();
                        let snap = next.without_secret();
                        i.local_acct = Some(next);
                        (tok, Some(snap))
                    }
                };
                (clear_vouches, prev_tok, next_tok, snapshot)
            });
            if clear_vouches {
                self.clear_vouches_locked();
            }
            self.log_err(
                ACCOUNT_STATE_FILE,
                self.persist_local_account_state(snapshot.as_ref()),
            );
            self.log_err(
                ENTITLEMENT_TOKEN_FILE,
                self.persist_entitlement_token(next_tok.as_bytes()),
            );
            if signs_in {
                self.set_signed_out_marker(false);
            }
            self.sign_in_ends_request_locked();
            (prev_tok, next_tok)
        };
        self.lift_deletion_hold(); // a sign-in; a nil or empty state lifts nothing
        self.reconcile_account_uplinks(prev_tok != next_tok);
        self.poke_entitlement_refresh();
        self.poke_vouch();
        Ok(())
    }
}
