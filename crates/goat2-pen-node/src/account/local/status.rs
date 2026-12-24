//! `account.status` and what it reads, the zero-relay gate's account half, the login URL rules and early-access
//! redemption.
//!
//! Ports `pen/internal/daemon/account.go`: `allowRelayUplinks` (956-968), `AccountStatus` (1325-1401), `nodeName`
//! (1403-1415), `resolveLoginURL` (1447-1459), `AccountRedeemEarlyAccessCode` (1464-1500), `validPushGatewayURL`
//! (2543-2561); `daemon.go:975-1003` (`reconcileAccountUplinks`); `account_join.go:186-196` (the join status the
//! joiner sets; its type is the protocol crate's `AccountMeshJoinStatus`, `account_join.go:30-51`).
//!
//! Owner: lane P2-G (account), part `local`.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use goat2_pen_proto::control::answers::{AccountMeshJoinStatus, AccountStatus};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::dirs::env_name;

use super::super::Account;
use super::super::client::{
    Client, ClientError, Ctx, DEFAULT_URL, EarlyAccessStatus, NO_SERVICE_YET, Sentinel,
    is_loopback_host, normalize_code, valid_early_access_code,
};
use super::claims::{
    decode_entitlement_early_access, entitlement_allows_relay, entitlement_refuses_relay,
};
use super::seams;
use crate::runtime::Core;
use crate::runtime::ports::ReachPolicy;
use crate::runtime::relays::halt;

/// What a start of the relay uplinks does (Go's `startUplinks`, daemon.go:824-852).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayStart {
    /// The gate refuses: no slots, and the board holds as `anonymous` unless a halt reason is already set.
    Anonymous,
    /// The gate is open but an account deletion runs or left its hold: no slots, the board halts as
    /// `account-deleted`.
    AccountDeleted,
    /// One uplink per configured relay.
    Open,
}

/// `os.Getenv(state.Env("LOGIN"))`: `GOAT2_PEN_LOGIN` (`GOAT2_DEV_PEN_LOGIN` on Dev).
pub fn login_env(ch: ChannelTag) -> String {
    std::env::var(env_name(ch, "LOGIN")).unwrap_or_default()
}

/// `resolveLoginURL` with the environment's value given: the first of the override, the saved URL, the environment
/// and [`DEFAULT_URL`] that is not empty once trimmed (trailing slashes dropped).
pub fn resolve_login_url_with(over: &str, saved: &str, env: &str) -> String {
    [over, saved, env, DEFAULT_URL]
        .iter()
        .map(|c| c.trim().trim_end_matches('/'))
        .find(|u| !u.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// `resolveLoginURL`.
pub fn resolve_login_url(ch: ChannelTag, over: &str, saved: &str) -> String {
    resolve_login_url_with(over, saved, &login_env(ch))
}

/// `validPushGatewayURL`: https, or http to a loopback host; the URL without trailing slashes.
pub fn valid_push_gateway_url(raw: &str) -> Result<String, String> {
    const SCHEME: &str = "daemon: push url must be https (or http for loopback)";
    let raw = raw.trim();
    let u = match url::Url::parse(raw) {
        Ok(u) => u,
        // Go parses a relative reference and then finds no scheme.
        Err(url::ParseError::RelativeUrlWithoutBase) => return Err(SCHEME.into()),
        Err(e) => {
            return Err(format!(
                "daemon: invalid push url: parse {}: {e}",
                goat2_pen_proto::control::go_quote(raw.as_bytes())
            ));
        }
    };
    let scheme = u.scheme();
    if (scheme != "http" && scheme != "https") || u.host_str().is_none_or(str::is_empty) {
        return Err(SCHEME.into());
    }
    if scheme == "http" && !is_loopback_host(&u) {
        return Err("daemon: plain http push url is only allowed for loopback hosts".into());
    }
    Ok(u.as_str().trim_end_matches('/').to_owned())
}

/// The account half of "meant to be reached": a signed-in node keeps its uplinks (`allowRelayUplinks`'s
/// `d.signedIn()`). P2-A asks it only for a member of its view; the rest of Go's rule is
/// [`Account::allow_relay_uplinks`].
pub(crate) struct SignedInReach(pub Weak<Account>);

impl ReachPolicy for SignedInReach {
    fn meant_to_be_reached(&self, _core: &Core) -> bool {
        self.0.upgrade().is_some_and(|a| a.signed_in())
    }
}

impl Account {
    /// `nodeName`: the name in the view, else config.json's, else "pen".
    pub fn node_name(&self) -> String {
        let v = self.core.view();
        if let Some(m) = v.members.get(&self.core.keys().sign_pub)
            && !m.name.is_empty()
        {
            return m.name.clone();
        }
        let name = self.core.config().name;
        if name.is_empty() { "pen".into() } else { name }
    }

    /// `allowRelayUplinks`: whether the node is meant to have relay uplinks.
    ///
    /// As Go (account.go:956-968): under `strict_relay_entitlement` only an entitlement that allows relaying opens
    /// the gate, whatever the zero-relay setting; it answers whether the node is meant to have uplinks, not whether
    /// they may open now (the deletion hold is [`Account::relay_start`]'s second check).
    pub fn allow_relay_uplinks(&self) -> bool {
        let token = self.entitlement_token();
        let s = self.core.settings();
        if s.strict_relay_entitlement {
            return entitlement_allows_relay(&token);
        }
        if !s.zero_relay_anonymous {
            return true;
        }
        if entitlement_refuses_relay(&token) {
            return false;
        }
        self.signed_in() || self.core.meant_to_be_reached()
    }

    /// The decision of Go's `startUplinks` under `relaysMu` (daemon.go:824-852), in its order: the gate
    /// ([`Account::allow_relay_uplinks`]) first, then the deletion hold (`deletionHolds`). The integrator routes the
    /// core's start through this (see the P2-G devlog, hand-off 7); call it under the link lifecycle lock.
    pub fn relay_start(&self) -> RelayStart {
        if !self.allow_relay_uplinks() {
            return RelayStart::Anonymous;
        }
        if self.deletion_holds() {
            return RelayStart::AccountDeleted;
        }
        RelayStart::Open
    }

    /// `reconcileAccountUplinks`: aligns the uplinks with the account and entitlement now held. Call with no lock held.
    pub fn reconcile_account_uplinks(&self, ent_changed: bool) {
        let allowed = self.allow_relay_uplinks();
        if !self.local.running.load(Ordering::SeqCst) {
            return;
        }
        let halted = self.core.relays().halted();
        if halted == halt::STOPPED || halted == halt::LEFT || halted == halt::FAIL_CLOSED {
            return;
        }
        if !allowed {
            if !halted.is_empty() {
                return; // already halted; its reason stays what set it
            }
            self.stop_uplinks(halt::ANONYMOUS);
            return;
        }
        if !halted.is_empty() || self.core.relays().snapshot(&[]).is_empty() {
            self.core.start_uplinks();
            return;
        }
        if ent_changed {
            seams::redial_uplinks(self);
        }
    }

    /// `stopUplinks(why)` and `publishRelaysLocked` under the link lifecycle lock (Go's `relaysMu`): the board halts
    /// as `why` (a gate halt keeps listing the configured relays) and P2-C's driver stops.
    pub(crate) fn stop_uplinks(&self, why: &str) {
        let _links = self.core.links_lock();
        self.stop_uplinks_locked(why);
    }

    pub(crate) fn stop_uplinks_locked(&self, why: &str) {
        if why == halt::ANONYMOUS {
            self.core.relays().hold(why);
        } else {
            self.core.relays().halt(why);
        }
        self.core.publish_relays();
        if let Some(links) = self.core.ports().links {
            links.stop(&self.core, why);
        }
    }

    /// `accountJoinStatus`: the joiner's current progress (one store: the joiner's controller, under its lock).
    pub fn mesh_join_status(&self) -> Option<AccountMeshJoinStatus> {
        self.account_join_status()
    }

    /// `setAccountJoinStatus` on the joiner's controller.
    pub fn set_mesh_join_status(&self, st: Option<AccountMeshJoinStatus>) {
        self.set_account_join_status(st);
    }

    /// `AccountStatus`: the binding and the local account in one epoch (under `acct_save`). The account id comes from
    /// `delete_intent.json`, then the local state, then the binding, never replacing a canonical id with a subject.
    pub fn account_status(&self) -> AccountStatus {
        let save = self.acct_save();
        let v = self.core.view();
        let intent = self.load_delete_intent().ok().flatten();
        let deleting = self.is_account_deleting() || intent.is_some();
        let signed_out_marker = self.is_signed_out_marker();
        let signed_in = self.signed_in();
        let mut out = AccountStatus {
            mesh_id: v.mesh_id.clone(),
            acct_gen: self.shared.acct_gen.load(Ordering::SeqCst),
            deleting,
            ..AccountStatus::default()
        };
        if let Some(i) = &intent {
            out.account_id.clone_from(&i.account_id);
            out.login_url.clone_from(&i.login_url);
        }
        self.local.cell.with(|i| {
            if let Some(st) = &i.local_acct {
                if out.account_id.is_empty() {
                    out.account_id.clone_from(&st.account_id);
                }
                if out.login_url.is_empty() {
                    out.login_url.clone_from(&st.login_url);
                }
                out.provider.clone_from(&st.provider);
                out.identities = st.identities.iter().map(|x| x.to_answer()).collect();
                out.push_devices.clone_from(&st.push_device_ids);
            }
        });
        if let Some(a) = &v.account {
            out.bound = true;
            out.sub.clone_from(&a.sub);
            if out.account_id.is_empty() {
                out.account_id = if a.account_id.is_empty() {
                    a.sub.clone()
                } else {
                    a.account_id.clone()
                };
            }
            if out.login_url.is_empty() {
                out.login_url.clone_from(&a.login_url);
            }
            if out.provider.is_empty() {
                out.provider.clone_from(&a.provider);
            }
        }
        if out.bound || !out.account_id.is_empty() {
            out.early_access = decode_entitlement_early_access(&self.entitlement_token());
            if let Some(ea) = &mut out.early_access {
                self.local.cell.with(|i| {
                    if i.count_account_id == out.account_id && !signed_out_marker && !deleting {
                        if i.active_hosts.is_some() {
                            ea.hosts_used = i.active_hosts;
                        }
                        if i.active_phones.is_some() {
                            ea.phones_used = i.active_phones;
                        }
                    }
                });
            }
        }
        out.signed_in = signed_in && !out.deleting && !signed_out_marker;
        drop(save);
        out.uplink = self.core.relays().uplink_state();
        out.mesh_join = self.mesh_join_status();
        out.mesh_vouch = self.mesh_vouch_status(&out.account_id, &v);
        out.fleet_reset_displaced = self.fleet_displaced(&out.account_id, &v.mesh_id);
        out
    }

    /// `AccountRedeemEarlyAccessCode`: redeems a code at the login service; a fresh entitlement in the answer (or from
    /// one refresh after it) is installed at once. The answer never carries the entitlement.
    pub async fn account_redeem_early_access_code(
        &self,
        ctx: &Ctx,
        code: &str,
        login_url: &str,
    ) -> Result<EarlyAccessStatus, ClientError> {
        if self.is_account_deleting() {
            return Err(Sentinel::AccountDeleting.into());
        }
        let normalized = normalize_code(code);
        if !valid_early_access_code(&normalized) {
            return Err(Sentinel::InvalidEarlyAccessCode.into());
        }
        let saved = self.account_status().login_url;
        let login_url = resolve_login_url(self.core.channel(), login_url, &saved);
        if login_url.is_empty() {
            return Err(ClientError::other(NO_SERVICE_YET));
        }
        let validated = valid_push_gateway_url(&login_url)
            .map_err(|e| ClientError::other(format!("daemon: invalid login url: {e}")))?;
        let acct_id = self.account_status().account_id.trim().to_owned();
        let bearer = self.entitlement_token();
        let now = (self.core.settings().now)();
        let client = Client::new(&validated);
        let mut res = client
            .redeem_early_access_code(ctx, Some(&self.id), &acct_id, &bearer, &normalized, now)
            .await?;
        drop(bearer);
        self.cache_entitlement_counts(&acct_id, res.active_hosts, res.active_phones);
        let ent = res.entitlement.trim().to_owned();
        if !ent.is_empty() {
            self.set_entitlement_token(&ent);
        } else if res.relay_allowed || res.redeemed {
            let now = (self.core.settings().now)();
            let mark = self.refresh_mark();
            let refreshed = client
                .refresh_entitlement(ctx, Some(&self.id), &acct_id, now)
                .await;
            self.note_refresh(&mark, &acct_id, refreshed.as_ref().err());
            match refreshed {
                Ok(r) if !r.entitlement.trim().is_empty() => {
                    self.cache_entitlement_counts(&acct_id, r.active_hosts, r.active_phones);
                    self.set_entitlement_token(&r.entitlement);
                }
                _ => self.poke_entitlement_refresh(),
            }
        }
        // Never hand the JWT back over the control reply.
        res.entitlement = Default::default();
        Ok(res)
    }
}

/// Registers the signed-in reach policy.
pub(crate) fn install_reach(acct: &Arc<Account>, at: &mut crate::runtime::Install<'_>) {
    at.reach(Arc::new(SignedInReach(Arc::downgrade(acct))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_urls() {
        assert_eq!(
            resolve_login_url_with(" https://a/ ", "https://b", ""),
            "https://a"
        );
        assert_eq!(
            resolve_login_url_with("", " https://b// ", "https://c"),
            "https://b"
        );
        assert_eq!(resolve_login_url_with(" ", "", "https://c/"), "https://c");
        assert_eq!(resolve_login_url_with("", "", ""), DEFAULT_URL);
        assert_eq!(
            valid_push_gateway_url(" https://push.example/ ").unwrap(),
            "https://push.example"
        );
        assert_eq!(
            valid_push_gateway_url("https://push.example/v1/").unwrap(),
            "https://push.example/v1"
        );
        assert_eq!(
            valid_push_gateway_url("http://127.0.0.1:9/").unwrap(),
            "http://127.0.0.1:9"
        );
        assert_eq!(
            valid_push_gateway_url("http://localhost:9").unwrap(),
            "http://localhost:9"
        );
        assert_eq!(
            valid_push_gateway_url("http://example.com").unwrap_err(),
            "daemon: plain http push url is only allowed for loopback hosts"
        );
        for bad in ["ftp://x", "push.example", "", "https://"] {
            assert!(valid_push_gateway_url(bad).is_err(), "{bad}");
        }
        assert_eq!(
            valid_push_gateway_url("ws://x").unwrap_err(),
            "daemon: push url must be https (or http for loopback)"
        );
    }
}
