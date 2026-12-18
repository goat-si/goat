//! Account deletion (`account.go:1914-2420`): the six-step `DeleteAccountCascade` with every step's outcome and its
//! partial failures, the deletion freeze, and the clean-ups it runs through the parts and lanes beside this one.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::sync::atomic::Ordering;

use goat2_pen_net::clock::Cancel;
use goat2_pen_store::account_state::LOGIN_FILE;
use serde::Serialize;

use super::login::under;
use super::seams::{DeleteIntent, LoginErr};
use crate::account::Account;

/// `DeleteAccountConfirmPhrase`.
pub const DELETE_ACCOUNT_CONFIRM_PHRASE: &str = "DELETE ACCOUNT";

const STEP_NAMES: [&str; 6] = [
    "freeze_admissions",
    "delete_remote_account",
    "revoke_devices_and_push",
    "unbind_mesh_account",
    "clear_local_state",
    "disconnect_account_uplinks",
];

/// `DeleteAccountOptions` (account.go:1915-1922).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteAccountOptions {
    pub account_id: String,
    pub login_url: String,
    pub disconnect_relay: bool,
    pub push_device_ids: Vec<String>,
    pub confirm: bool,
    pub confirm_phrase: String,
}

/// `DeleteAccountStep`: one named step's outcome (`ok`, `skipped` or `failed`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DeleteAccountStep {
    pub step: String,
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// `DeleteAccountResult`: the deterministic six-step result, encoded as Go encodes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DeleteAccountResult {
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    pub completed: bool,
    pub deleted: bool,
    #[serde(rename = "needsApproval", skip_serializing_if = "is_false")]
    pub needs_approval: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<DeleteAccountStep>,
}

impl DeleteAccountResult {
    fn step(&mut self, step: &str, status: &str, detail: impl Into<String>) {
        self.steps.push(DeleteAccountStep {
            step: step.into(),
            status: status.into(),
            detail: detail.into(),
        });
    }

    /// Every step after `from` skipped with `detail`.
    fn skip_rest(&mut self, from: usize, detail: &str) {
        for name in &STEP_NAMES[from..] {
            self.step(name, "skipped", detail);
        }
    }
}

/// Go's `errors.Join`: the texts of the errors there are, one per line; none when there are none.
fn join_errs(errs: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    let list: Vec<String> = errs.into_iter().flatten().collect();
    (!list.is_empty()).then(|| list.join("\n"))
}

/// Clears `accountDeleting` when the cascade ends (Go's deferred store).
struct Deleting<'a>(&'a Account);

impl Drop for Deleting<'_> {
    fn drop(&mut self) {
        self.0.shared.deleting.store(false, Ordering::SeqCst);
    }
}

/// On the way out of a gated node's cascade, a deletion that left the account in place lifts the relay hold again,
/// so a later plain logout is not held (account.go:2062-2070).
struct Hold<'a>(&'a Account);

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        let a = self.0;
        let _links = a.core.links_lock();
        if a.joiner.seams.signed_in(a).unwrap_or(false)
            && let Err(e) = a.joiner.seams.set_deletion_hold(a, false)
        {
            a.core.log(&e);
        }
    }
}

impl Account {
    /// `beginAccountDeletion`: false when a deletion already runs.
    fn begin_account_deletion(&self) -> bool {
        let _links = self.core.links_lock();
        if self
            .shared
            .deleting
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        if let Err(e) = self.joiner.seams.forget_relay_reached_up(self) {
            self.core.log(&e);
        }
        true
    }

    /// The clients lane's `tempWeb.revokeAll` and `closeTempWebClients(nil)`.
    fn revoke_temp_web(&self) -> Option<String> {
        let c = self.hooks.clients()?;
        c.revoke_all_temp_web(self.now_ms()).err()
    }

    /// `DeleteAccountCascade`: the six steps, after an explicit confirmation (`Confirm` and the phrase
    /// `DELETE ACCOUNT`) and before any destructive step. The result reports every step; the error, when there is
    /// one, is the first step's failure.
    pub async fn delete_account_cascade(
        &self,
        ctx: &Cancel,
        opts: DeleteAccountOptions,
    ) -> (DeleteAccountResult, Option<String>) {
        let seams = &self.joiner.seams;
        if !opts.confirm || opts.confirm_phrase != DELETE_ACCOUNT_CONFIRM_PHRASE {
            let account_id = if opts.account_id.is_empty() {
                seams
                    .account_status(self)
                    .map(|s| s.account_id)
                    .unwrap_or_default()
            } else {
                opts.account_id.clone()
            };
            let res = DeleteAccountResult {
                account_id,
                needs_approval: true,
                status: "needs_approval".into(),
                message: "Account deletion is irreversible; confirm explicitly before deleting."
                    .into(),
                ..DeleteAccountResult::default()
            };
            return (res, None);
        }
        if !self.begin_account_deletion() {
            let e = LoginErr::AccountDeleting.to_string();
            let res = DeleteAccountResult {
                error: e.clone(),
                ..DeleteAccountResult::default()
            };
            return (res, Some(e));
        }
        let _deleting = Deleting(self);
        let v = self.core.view();
        let (prev, intent_load_err) = match seams.load_delete_intent(self) {
            Ok(p) => (p, None),
            Err(e) => (None, Some(e)),
        };
        let has_intent = prev.is_some();
        let mut intent = DeleteIntent {
            started_at_ms: self.now_ms(),
            ..DeleteIntent::default()
        };
        if let Some(p) = prev {
            // Never reuse an already-finished remote delete intent of another account.
            if !p.remote_deleted
                || opts.account_id.is_empty()
                || p.account_id.is_empty()
                || p.account_id == opts.account_id
            {
                intent = p;
            }
        }
        // The account id and login URL: delete_intent.json, then the options, the local state, the mesh binding.
        let mut account_id = intent.account_id.clone();
        let mut login_url = intent.login_url.clone();
        if account_id.is_empty() {
            account_id.clone_from(&opts.account_id);
        }
        if login_url.is_empty() {
            login_url.clone_from(&opts.login_url);
        }
        let mut push_devices = opts.push_device_ids.clone();
        let mut has_remote_binding = v.account.is_some();
        let (local, local_err) = match seams.local_account(self) {
            Ok(l) => (l, None),
            Err(e) => (None, Some(e)),
        };
        if let Some(st) = &local {
            if !st.entitlement_raw.is_empty() {
                has_remote_binding = true;
            }
            if account_id.is_empty() {
                account_id.clone_from(&st.account_id);
            }
            if login_url.is_empty() {
                login_url.clone_from(&st.login_url);
            }
            for dev in &st.push_device_ids {
                if !push_devices.contains(dev) {
                    push_devices.push(dev.clone());
                }
            }
        }
        if let Some(a) = &v.account {
            if account_id.is_empty() {
                account_id = if a.account_id.is_empty() {
                    a.sub.clone()
                } else {
                    a.account_id.clone()
                };
            }
            if login_url.is_empty() {
                login_url.clone_from(&a.login_url);
            }
        }
        intent.account_id.clone_from(&account_id);
        intent.login_url.clone_from(&login_url);
        let mut res = DeleteAccountResult {
            account_id: account_id.clone(),
            ..DeleteAccountResult::default()
        };
        let mut first_err: Option<String> = None;
        let record = |e: &Option<String>, first: &mut Option<String>| {
            if first.is_none() {
                first.clone_from(e);
            }
        };

        // Step 1: freeze_admissions. A gated node persists its relay hold first: without it nothing is deleted.
        let _hold = if self.core.settings().zero_relay_anonymous {
            let held = {
                let _links = self.core.links_lock();
                seams.set_deletion_hold(self, true)
            };
            if let Err(e) = held {
                res.step(STEP_NAMES[0], "failed", e.clone());
                res.skip_rest(
                    1,
                    "blocked: the relay hold could not be persisted; nothing deleted",
                );
                res.error.clone_from(&e);
                return (res, Some(e));
            }
            Some(Hold(self))
        } else {
            None
        };
        let intent_save_err = seams.save_delete_intent(self, &intent).err();
        let (fence_err, temp_web_freeze_err) = {
            let _save = self
                .shared
                .acct_save
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.shared.acct_gen.fetch_add(1, Ordering::SeqCst);
            let fence_err = self.joiner.flights.forget().err();
            self.cancel_account_join_non_blocking(true);
            if let Some(c) = self.hooks.clients() {
                c.clear_phone_admits();
            }
            (fence_err, self.revoke_temp_web())
        };
        let (closed, closed_err) = split(seams.close_all_account_sessions(self));
        let (pending, pending_err) = split(seams.pending_clear_all(self));
        let (invites, invites_err) = split(seams.cancel_all_live_invites(self, self.now_ms()));
        let (svc_invites, svc_err) = split(seams.clear_service_invites(self));
        let freeze = join_errs([
            fence_err,
            intent_load_err,
            intent_save_err,
            temp_web_freeze_err,
            pending_err,
            invites_err,
            closed_err,
            svc_err,
            local_err,
        ]);
        match freeze {
            Some(e) => {
                record(&Some(e.clone()), &mut first_err);
                res.step(STEP_NAMES[0], "failed", e);
            }
            None => res.step(
                STEP_NAMES[0],
                "ok",
                format!(
                    "closed={closed} pending={pending} invites={invites} serviceInvites={svc_invites} intentPersisted=true"
                ),
            ),
        }

        // Step 2: delete_remote_account, before the local wipe so a retry keeps the account id and login URL.
        let mut remote_blocked = false;
        if intent.remote_deleted {
            res.step(
                STEP_NAMES[1],
                "skipped",
                "already deleted remotely in prior attempt",
            );
        } else if (account_id.is_empty() && v.account.is_none())
            || (login_url.is_empty() && !has_remote_binding)
        {
            // Nothing bound remotely: RemoteDeleted is persisted before the local state is cleared, so the intent
            // file is only ever removed once it holds.
            intent.remote_deleted = true;
            let e = seams.save_delete_intent(self, &intent).err();
            record(&e, &mut first_err);
            res.step(
                STEP_NAMES[1],
                "skipped",
                "no login service or account id configured",
            );
        } else if login_url.is_empty() || account_id.is_empty() {
            let e = "cannot delete remote account without login URL and account ID".to_owned();
            record(&Some(e.clone()), &mut first_err);
            remote_blocked = true;
            res.step(STEP_NAMES[1], "failed", e);
        } else {
            match under(ctx, seams.delete_account(self, &login_url, &account_id)).await {
                Err(e) if has_intent && e.is(&LoginErr::AccountNotFound) => {
                    // A retry of a persisted intent: a 404 means an earlier attempt deleted it.
                    intent.remote_deleted = true;
                    let se = seams.save_delete_intent(self, &intent).err();
                    record(&se, &mut first_err);
                    res.step(
                        STEP_NAMES[1],
                        "ok",
                        "already deleted remotely (404 on retry of persisted intent)",
                    );
                }
                Err(e) => {
                    record(&Some(e.to_string()), &mut first_err);
                    remote_blocked = true;
                    res.step(STEP_NAMES[1], "failed", e.to_string());
                }
                Ok(()) => {
                    intent.remote_deleted = true;
                    let se = seams.save_delete_intent(self, &intent).err();
                    record(&se, &mut first_err);
                    res.step(STEP_NAMES[1], "ok", "deleted remotely");
                }
            }
        }
        if remote_blocked {
            // delete_intent.json, the local state and the binding stay, so a retry completes cleanly.
            res.skip_rest(
                2,
                "blocked: remote account deletion failed; local state preserved for retry",
            );
            res.error = first_err.clone().unwrap_or_default();
            return (res, first_err);
        }

        // Step 3: revoke_devices_and_push.
        let (clients, sessions, ids, svc_revoke_err) =
            match seams.revoke_all_service_clients_with_ids(self).await {
                Ok((c, s, ids)) => (c, s, ids, None),
                Err(e) => (0, 0, Vec::new(), Some(e)),
            };
        for id in ids {
            if !id.is_empty() && !push_devices.contains(&id) {
                push_devices.push(id);
            }
        }
        let configured = seams.push_revoker_configured(self);
        let mut push_err = None;
        let mut invoked = false;
        if !push_devices.is_empty() && configured {
            invoked = true;
            push_err = seams
                .on_push_revoke(self, &account_id, &push_devices)
                .await
                .err();
        }
        let clear_err = seams.clear_push_device_ids(self).err();
        let n = push_devices.len();
        if let Some(e) = join_errs([svc_revoke_err, push_err, clear_err]) {
            record(&Some(e.clone()), &mut first_err);
            res.step(STEP_NAMES[2], "failed", e);
        } else if !invoked && !configured {
            if n == 0 && (clients > 0 || sessions > 0) {
                res.step(
                    STEP_NAMES[2],
                    "ok",
                    format!("clients={clients} sessions={sessions} pushDevices=0"),
                );
            } else {
                res.step(
                    STEP_NAMES[2],
                    "skipped",
                    format!("push revoker not configured (clients={clients} sessions={sessions} pushDevices={n})"),
                );
            }
        } else if !invoked && clients == 0 && sessions == 0 {
            res.step(
                STEP_NAMES[2],
                "skipped",
                "no push devices or service clients to revoke",
            );
        } else {
            res.step(
                STEP_NAMES[2],
                "ok",
                format!("clients={clients} sessions={sessions} pushDevices={n}"),
            );
        }

        // Step 4: unbind_mesh_account.
        let old_sub = self.core.view().account.as_ref().map(|a| a.sub.clone());
        match old_sub {
            None => res.step(STEP_NAMES[3], "skipped", "mesh already unbound"),
            Some(sub) => match seams.unbind_account(self).await {
                Err(e) => {
                    record(&Some(e.clone()), &mut first_err);
                    res.step(STEP_NAMES[3], "failed", e);
                }
                Ok(()) => {
                    if !sub.is_empty()
                        && let Some(c) = self.hooks.clients()
                    {
                        c.release_owner_lineage(&sub);
                    }
                    res.step(STEP_NAMES[3], "ok", "mesh account unbound");
                }
            },
        }

        // Step 5: clear_local_state.
        let (forgets, forget_err) = split(seams.forgets_clear_all(self));
        let pending_err2 = seams.pending_clear_all(self).err();
        let (
            cleared_err,
            acct_file_err,
            fence_err2,
            ent_file_err,
            room_key_err,
            temp_web_err,
            login_file_err,
        ) = {
            let _save = self
                .shared
                .acct_save
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let cleared_err = seams.clear_local_account_locked(self).err();
            self.clear_vouches_locked();
            let acct_file_err = seams.persist_local_account_state_none(self).err();
            let fence_err2 = self.joiner.flights.forget().err();
            self.cancel_account_join_non_blocking(true);
            let ent_file_err = seams.persist_entitlement_token_none(self).err();
            let room_key_err = self.hooks.clients().and_then(|c| c.clear_room_keys().err());
            let temp_web_err = self.revoke_temp_web();
            let login_file_err = match std::fs::remove_file(self.core.home().path(LOGIN_FILE)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Some(e.to_string()),
                _ => None,
            };
            (
                cleared_err,
                acct_file_err,
                fence_err2,
                ent_file_err,
                room_key_err,
                temp_web_err,
                login_file_err,
            )
        };
        // delete_intent.json goes only once the remote deletion holds and the credential files are gone.
        let intent_rm_err =
            if intent.remote_deleted && acct_file_err.is_none() && ent_file_err.is_none() {
                seams.remove_delete_intent(self).err()
            } else {
                None
            };
        let cleared = join_errs([
            forget_err,
            fence_err2,
            pending_err2,
            acct_file_err,
            ent_file_err,
            room_key_err,
            temp_web_err,
            login_file_err,
            intent_rm_err,
            cleared_err,
        ]);
        match cleared {
            Some(e) => {
                record(&Some(e.clone()), &mut first_err);
                res.step(STEP_NAMES[4], "failed", e);
            }
            None => res.step(
                STEP_NAMES[4],
                "ok",
                format!("forgets={forgets} secretsZeroed=true"),
            ),
        }

        // Step 6: disconnect_account_uplinks.
        if let Some(h) = &self.joiner.opts.delete_before_uplinks {
            h();
        }
        let _ = seams.close_all_account_sessions(self);
        if opts.disconnect_relay || self.core.settings().zero_relay_anonymous {
            // A gated node's hold is on since step 1: only a sign-in reopens its uplinks.
            self.core.stop_uplinks("account-deleted");
            self.core.publish_relays();
            res.step(
                STEP_NAMES[5],
                "ok",
                "disconnected relay uplinks (zero-relay mode)",
            );
        } else {
            res.step(
                STEP_NAMES[5],
                "skipped",
                "relay uplinks kept active (not in zero-relay mode)",
            );
        }
        res.completed = first_err.is_none();
        res.deleted = res.completed;
        res.error = first_err.clone().unwrap_or_default();
        (res, first_err)
    }
}

fn split<T: Default>(r: Result<T, String>) -> (T, Option<String>) {
    match r {
        Ok(v) => (v, None),
        Err(e) => (T::default(), Some(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_shapes_match_go() {
        let needs = DeleteAccountResult {
            account_id: "acct".into(),
            needs_approval: true,
            status: "needs_approval".into(),
            message: "m".into(),
            ..DeleteAccountResult::default()
        };
        let b = goat2_pen_proto::control::goencode::marshal(&needs).unwrap();
        assert_eq!(
            String::from_utf8(b).unwrap(),
            r#"{"accountId":"acct","completed":false,"deleted":false,"needsApproval":true,"status":"needs_approval","message":"m"}"#
        );
        let mut done = DeleteAccountResult::default();
        done.step("freeze_admissions", "ok", "closed=0");
        done.step("delete_remote_account", "skipped", "");
        done.completed = true;
        done.deleted = true;
        let b = goat2_pen_proto::control::goencode::marshal(&done).unwrap();
        assert_eq!(
            String::from_utf8(b).unwrap(),
            r#"{"completed":true,"deleted":true,"steps":[{"step":"freeze_admissions","status":"ok","detail":"closed=0"},{"step":"delete_remote_account","status":"skipped"}]}"#
        );
    }

    #[test]
    fn errors_join_as_go() {
        assert_eq!(join_errs([None, None]), None);
        assert_eq!(
            join_errs([Some("a".into()), None, Some("b".into())]),
            Some("a\nb".into())
        );
    }
}
