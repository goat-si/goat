//! Signing out (`account.logout` and a pending `goat2-pen logout` request) and revoking the account's push devices.
//!
//! Ports `pen/internal/daemon/account.go:1780-1912` (`AccountLogoutResult`, `AccountLogout`, `AccountLogoutContext`,
//! `accountLogout`) and `2422-2624` (`pushRevokeContext`, `pruneLocalPushDevices`, `notifyPushRevokeForDevices`,
//! `notifyPushRevokeForDevicesAsync`, `validPushDeviceID`, `NewHTTPPushRevoker`).
//!
//! Owner: lane P2-G (account), part `local`.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures_util::future::BoxFuture;
use goat2_pen_proto::control::answers::AccountLogoutResult;
use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};

use super::super::Account;
use super::super::client::{Client, Ctx};
use super::entitlement::ViewSpan;
use super::seams;
use super::signout::sign_out_pending;
use super::state::{ACCOUNT_STATE_FILE, trim_bytes};
use super::status::valid_push_gateway_url;
use crate::runtime::options::Clock;

/// `pushRevokeTimeout`.
pub const PUSH_REVOKE_TIMEOUT: Duration = Duration::from_secs(15);

/// The revocation call: the context, the account id and the device ids.
pub type PushRevokeFn =
    dyn Fn(Ctx, String, Vec<String>) -> BoxFuture<'static, Result<(), String>> + Send + Sync;

/// `Options.OnPushRevoke`: revokes `device_ids` of `account_id` at the push gateway.
#[derive(Clone)]
pub struct PushRevoker(pub Arc<PushRevokeFn>);

impl std::fmt::Debug for PushRevoker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PushRevoker")
    }
}

impl PushRevoker {
    pub(crate) async fn call(
        &self,
        ctx: Ctx,
        account_id: String,
        ids: Vec<String>,
    ) -> Result<(), String> {
        (self.0)(ctx, account_id, ids).await
    }
}

/// `pushRevokeContext`: `ctx` when it has a deadline, else `ctx` bounded by [`PUSH_REVOKE_TIMEOUT`].
pub fn push_revoke_context(ctx: &Ctx) -> Ctx {
    if ctx.deadline().is_some() {
        return ctx.clone();
    }
    ctx.with_timeout(PUSH_REVOKE_TIMEOUT)
}

/// `validPushDeviceID`: 1 to 128 bytes of `[A-Za-z0-9_.:-]`, no "..".
pub fn valid_push_device_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && !id.contains("..")
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
}

/// `NewHTTPPushRevoker`: signed `DELETE /v1/push/devices/{deviceId}` calls to `base_url` (https, or http to loopback);
/// 200, 204 and 404 succeed. Redirects are not followed. `now` is the clock (the system's when none).
pub fn new_http_push_revoker(
    base_url: &str,
    id: Option<PenIdentity>,
    now: Option<Clock>,
) -> Result<PushRevoker, String> {
    let id = id.ok_or_else(|| "daemon: identity is required for push revoker".to_owned())?;
    let base = valid_push_gateway_url(base_url)?;
    let now: Clock = now.unwrap_or_else(|| Arc::new(SystemTime::now));
    let id = Arc::new(id);
    Ok(PushRevoker(Arc::new(
        move |ctx: Ctx, account_id: String, ids: Vec<String>| {
            let (base, id, now) = (base.clone(), Arc::clone(&id), Arc::clone(&now));
            Box::pin(async move {
                let mut errs = Vec::new();
                for dev in ids {
                    if !valid_push_device_id(&dev) {
                        errs.push(format!(
                            "invalid push device id {}",
                            go_quote(dev.as_bytes())
                        ));
                        continue;
                    }
                    let ts = super::super::client::go_unix_ms(now());
                    let msg = format!("pen-push/1 unregister\0{dev}\0{account_id}\0{ts}");
                    let sig = match id.sign_ed25519(msg.as_bytes()) {
                        Ok(s) => encode_b64url(&s),
                        Err(e) => {
                            errs.push(e.to_string());
                            continue;
                        }
                    };
                    // Every valid id is made of characters url.PathEscape leaves as they are.
                    let endpoint = format!("{base}/v1/push/devices/{dev}");
                    let headers = vec![
                        ("X-Pen-Account-Id", account_id.clone()),
                        ("X-Pen-Timestamp", ts.to_string()),
                        ("X-Pen-Signature", sig),
                        ("X-Pen-Sign-Pub", id.sign_pub_b64()),
                    ];
                    match Client::plain_request(
                        &ctx,
                        "DELETE",
                        &endpoint,
                        headers,
                        PUSH_REVOKE_TIMEOUT,
                        4096,
                    )
                    .await
                    {
                        Err(e) => errs.push(e.to_string()),
                        Ok((status, body)) => {
                            if !matches!(status, 200 | 204 | 404) {
                                errs.push(format!(
                                    "push unregister {dev} answered {status}: {}",
                                    String::from_utf8_lossy(trim_bytes(&body))
                                ));
                            }
                        }
                    }
                }
                if errs.is_empty() {
                    Ok(())
                } else {
                    Err(errs.join("\n"))
                }
            })
        },
    )))
}

/// Go's `%v` of a `[]string`: `[a b]`.
fn go_list(ids: &[String]) -> String {
    format!("[{}]", ids.join(" "))
}

impl Account {
    fn bound_account_id(&self) -> String {
        let v = self.core.view();
        match &v.account {
            Some(a) if !a.account_id.is_empty() => a.account_id.clone(),
            Some(a) => a.sub.clone(),
            None => String::new(),
        }
    }

    /// `AccountLogoutContext`.
    pub async fn account_logout_context(&self, ctx: &Ctx) -> Result<AccountLogoutResult, String> {
        self.account_logout(ctx, false).await.0
    }

    /// `accountLogout`: signs out (`requested`: only for a pending `goat2-pen logout` request, decided under
    /// `acct_save`). One sign-out at a time, push revocation and teardown included. A failed write of the cleared files
    /// still revokes and tears down, then returns the error and keeps any request for a retry. The second value
    /// reports a sign-out that ran.
    pub async fn account_logout(
        &self,
        ctx: &Ctx,
        requested: bool,
    ) -> (Result<AccountLogoutResult, String>, bool) {
        self.account_logout_when(ctx, requested, None).await
    }

    /// `AccountLogout` from the view hook of a lost binding (`span`, the transition the hook saw): it runs only when
    /// the last sign-in was applied before the unbinding view was published ([`ViewSpan::unbinding_follows`], decided
    /// under `acct_save`), so a late view event cannot clear a sign-in that came after that view. Like Go, which logs
    /// out at the publication itself (daemon.go:1327-1331), it does not look at the view of the moment. The second value
    /// reports a sign-out that ran.
    pub(crate) async fn account_logout_if_unbound(
        &self,
        ctx: &Ctx,
        span: ViewSpan,
    ) -> (Result<AccountLogoutResult, String>, bool) {
        self.account_logout_when(ctx, false, Some(span)).await
    }

    async fn account_logout_when(
        &self,
        ctx: &Ctx,
        requested: bool,
        unbound: Option<ViewSpan>,
    ) -> (Result<AccountLogoutResult, String>, bool) {
        let _one = self.shared.logout.lock().await;
        let clients = self.hooks.clients().cloned();
        let (mut account_id, push, had_ent, had_account, generation, errs) = {
            let _save = self.acct_save();
            if requested && !sign_out_pending(self.core.home()) {
                return (Ok(AccountLogoutResult::default()), false);
            }
            if let Some(span) = unbound
                && !span.unbinding_follows(self.signin_mark())
            {
                return (Ok(AccountLogoutResult::default()), false);
            }
            let generation = self.bump_acct_gen_locked();
            let mut errs: Vec<String> = Vec::new();
            // The fence first (#5558): no sign-in started before this sign-out may finish after it.
            if let Err(e) = self.joiner.flights.forget() {
                errs.push(e);
            }
            let (account_id, push, had_ent, had_account) = self.local.cell.with(|i| {
                i.clear_counts();
                match i.local_acct.take() {
                    Some(prev) => {
                        let had_ent = !prev.entitlement_raw.is_empty();
                        let had_account = had_ent || !prev.account_id.trim().is_empty();
                        (
                            prev.account_id.clone(),
                            prev.push_device_ids.clone(),
                            had_ent,
                            had_account,
                        )
                    }
                    None => Default::default(),
                }
            });
            self.clear_vouches_locked();
            let mut push_err = |r: Result<(), String>| {
                if let Err(e) = r {
                    errs.push(e);
                }
            };
            push_err(self.persist_local_account_state(None));
            push_err(self.persist_entitlement_token(b""));
            push_err(clients.as_ref().map_or(Ok(()), |c| c.clear_room_keys()));
            if let Some(c) = &clients {
                c.clear_phone_admits();
            }
            push_err(self.pending_clear_qr_challenges());
            push_err(clients.as_ref().map_or(Ok(()), |c| {
                c.revoke_all_temp_web(self.core.now_ms()).map(|_| ())
            }));
            self.set_signed_out_marker(true);
            // Before acct_save is released: a background account join must not clear account-signed-out or re-bind.
            self.cancel_account_join_non_blocking(true);
            self.clear_fleet_displaced();
            self.remove_fleet_reset_pending();
            (account_id, push, had_ent, had_account, generation, errs)
        };
        if let Some(c) = &clients {
            c.close_account_verified_clients();
        }
        if !push.is_empty()
            && let Some(revoke) = &self.opts.local.on_push_revoke
        {
            if account_id.is_empty() {
                account_id = self.bound_account_id();
            }
            if let Err(e) = revoke
                .call(push_revoke_context(ctx), account_id, push)
                .await
            {
                self.core.log(&format!("push revoke on logout: {e}"));
            }
        }
        let relay_mode = if self.core.settings().zero_relay_anonymous {
            // A node still meant to be reached keeps its uplinks; decided under the link lifecycle lock.
            let keep = {
                let _links = self.core.links_lock();
                let keep = self.allow_relay_uplinks();
                if !keep {
                    self.stop_uplinks_locked("signed-out");
                }
                keep
            };
            if keep && had_ent {
                seams::redial_uplinks(self); // the kept uplinks dial again without the entitlement
            }
            "zero-relay-anonymous"
        } else {
            if had_ent {
                seams::redial_uplinks(self);
            }
            "relay-active"
        };
        if !errs.is_empty() {
            return (Err(errs.join("\n")), true);
        }
        {
            let _save = self.acct_save();
            if self
                .shared
                .acct_gen
                .load(std::sync::atomic::Ordering::SeqCst)
                == generation
            {
                self.drop_sign_out_request();
            }
        }
        let res = AccountLogoutResult {
            signed_out: true,
            had_account,
            mesh_bound: self.core.view().account.is_some(),
            relay_mode: relay_mode.into(),
            account: self.account_status(),
        };
        (Ok(res), true)
    }

    /// `pruneLocalPushDevices`: drops `device_ids` (deduplicated) from the cached push devices, saving
    /// `account_state.json` when that changed; the account id and the unique ids.
    pub fn prune_local_push_devices(&self, device_ids: &[String]) -> (String, Vec<String>) {
        let mut unique: Vec<String> = Vec::new();
        for id in device_ids {
            let id = id.trim();
            if !id.is_empty() && !unique.iter().any(|u| u == id) {
                unique.push(id.to_owned());
            }
        }
        if unique.is_empty() {
            return (String::new(), Vec::new());
        }
        let mut account_id = {
            let _save = self.acct_save();
            let (account_id, snapshot) = self.local.cell.with(|i| {
                let Some(st) = &mut i.local_acct else {
                    return (String::new(), None);
                };
                let before = st.push_device_ids.len();
                st.push_device_ids.retain(|d| !unique.contains(d));
                let snap = (st.push_device_ids.len() != before).then(|| st.without_secret());
                (st.account_id.clone(), snap)
            });
            if let Some(snap) = snapshot
                && let Err(e) = self.persist_local_account_state(Some(&snap))
            {
                self.core.log(&format!("{ACCOUNT_STATE_FILE}: {e}"));
            }
            account_id
        };
        if account_id.is_empty() {
            account_id = self.bound_account_id();
        }
        (account_id, unique)
    }

    /// `notifyPushRevokeForDevices`: prunes, then revokes with no lock held.
    pub async fn notify_push_revoke_for_devices(&self, ctx: &Ctx, device_ids: &[String]) {
        let (account_id, unique) = self.prune_local_push_devices(device_ids);
        let Some(revoke) = self.opts.local.on_push_revoke.clone() else {
            return;
        };
        if unique.is_empty() {
            return;
        }
        let list = go_list(&unique);
        if let Err(e) = revoke
            .call(push_revoke_context(ctx), account_id, unique)
            .await
        {
            self.core.log(&format!("push revoke ({list}): {e}"));
        }
    }

    /// `notifyPushRevokeForDevicesAsync`: prunes now; the remote revocation runs in the background, bounded by
    /// [`PUSH_REVOKE_TIMEOUT`], so a slow gateway never stalls the caller.
    pub fn notify_push_revoke_for_devices_async(&self, device_ids: &[String]) {
        let (account_id, unique) = self.prune_local_push_devices(device_ids);
        let Some(revoke) = self.opts.local.on_push_revoke.clone() else {
            return;
        };
        if unique.is_empty() {
            return;
        }
        let core = Arc::clone(&self.core);
        tokio::spawn(async move {
            let list = go_list(&unique);
            let ctx = Ctx::background().with_timeout(PUSH_REVOKE_TIMEOUT);
            if let Err(e) = revoke.call(ctx, account_id, unique).await {
                core.log(&format!("push revoke ({list}): {e}"));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_device_ids_and_revoker_urls() {
        assert!(valid_push_device_id("dev_1.a:b-c"));
        assert!(!valid_push_device_id(""));
        assert!(!valid_push_device_id("a..b"));
        assert!(!valid_push_device_id("a/b"));
        assert!(!valid_push_device_id(&"a".repeat(129)));
        assert_eq!(
            new_http_push_revoker("https://push.example", None, None).unwrap_err(),
            "daemon: identity is required for push revoker"
        );
        let id = PenIdentity::generate().unwrap();
        assert_eq!(
            new_http_push_revoker("http://push.example", Some(id), None).unwrap_err(),
            "daemon: plain http push url is only allowed for loopback hosts"
        );
        assert_eq!(go_list(&["a".into(), "b".into()]), "[a b]");
    }

    #[tokio::test(start_paused = true)]
    async fn push_contexts_keep_a_deadline_or_get_one() {
        let ctx = Ctx::background();
        let p = push_revoke_context(&ctx);
        assert!(p.deadline().is_some());
        let d = Ctx::background().with_timeout(Duration::from_secs(1));
        assert_eq!(push_revoke_context(&d).deadline(), d.deadline());
    }
}
