//! The account lane as lane P2-B's account hooks ([`AccountHooks`]): the account steps Go runs inside the daemon's
//! `replaceMesh`, `leave` and `revoke` and the deletion guard of invites, joins and adopts
//! (`isAccountDeleting`), through the account's own functions (`acct_save` and
//! `bump_acct_gen_locked`, the clients lane's [`super::ports::ClientHooks`], the pending book, the login client's
//! `Forget` and `notify_push_revoke_for_devices`). The integrator hands [`Account::membership_hooks`] to
//! `Membership::set_account_hooks`.
//!
//! Owner: lane P2-G (account). Ports `pen/internal/daemon/ops.go:60-63` (`revoke`), `:118-137` (`leave`) and
//! `:313-332` (`replaceMesh`), and `account.go:100-102` (`isAccountDeleting`) as `control.go:733`, `accept.go:311`
//! and `ops.go:191`, `:239` ask it.

use std::sync::{Arc, Weak};
use std::time::{Duration, UNIX_EPOCH};

use futures_util::future::BoxFuture;

use super::Account;
use super::client::{Client, Ctx};
use super::joiner::HeldSignIn;
use crate::membership::{ACCOUNT_DELETING, AccountHooks, TakenJoin};

/// The bound on each account step of a leave (Go's 10 s contexts, `ops.go:121` and `:133`).
pub(crate) const LEAVE_STEP_TIMEOUT: Duration = Duration::from_secs(10);

/// The account, held weakly (the membership lane never keeps it alive).
struct MembershipHooks(Weak<Account>);

impl AccountHooks for MembershipHooks {
    fn deleting(&self) -> bool {
        // an account dropped with its daemon runs no deletion
        self.0.upgrade().is_some_and(|a| a.is_account_deleting())
    }

    fn deletion_epoch(&self) -> u64 {
        self.0.upgrade().map_or(0, |a| a.deletion_epoch())
    }

    fn replace_mesh<'a>(
        &'a self,
        since: u64,
        commit: Box<dyn FnOnce() -> Result<(), String> + 'a>,
    ) -> Result<(), String> {
        match self.0.upgrade() {
            Some(a) => a.replace_mesh_fenced(since, commit),
            None => commit(),
        }
    }

    fn mesh_swapping(&self) {
        if let Some(a) = self.0.upgrade() {
            a.drop_fleet_reset_for_swap();
        }
    }

    fn leave_refused(&self) -> Option<String> {
        let running = self.0.upgrade().is_some_and(|a| a.fleet_reset_running());
        running.then(|| {
            "the account's fleet is being reset to this mesh; leave after that ends".to_owned()
        })
    }

    fn take_account_join(&self) -> Option<TakenJoin> {
        let a = self.0.upgrade()?;
        a.remove_fleet_reset_pending(); // it is about the mesh that goes
        Some(Box::new(a.take_account_join()))
    }

    fn finish_invite_join(&self, taken: Option<TakenJoin>) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let Some(a) = self.0.upgrade() else {
                return false;
            };
            let taken = taken.and_then(|t| t.downcast::<(u64, Option<HeldSignIn>)>().ok());
            a.finish_invite_join(taken.map(|t| *t)).await
        })
    }

    fn leaving(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some(a) = self.0.upgrade() {
                a.leave_account_steps().await;
            }
        })
    }

    fn revoked<'a>(&'a self, node_id: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Some(a) = self.0.upgrade() {
                // ops.go:60-63 runs under the daemon's run context: pushRevokeContext bounds it.
                a.notify_push_revoke_for_devices(&Ctx::background(), &[node_id.to_owned()])
                    .await;
            }
        })
    }
}

impl Account {
    /// This account as P2-B's [`AccountHooks`] (for `Membership::set_account_hooks`), holding the account weakly.
    pub fn membership_hooks(self: &Arc<Self>) -> Arc<dyn AccountHooks> {
        Arc::new(MembershipHooks(Arc::downgrade(self)))
    }

    /// `replaceMesh`'s account fence (`ops.go:300-332`): under `acctSave`, first the refusal of a replacement an
    /// account deletion overtook ([`ACCOUNT_DELETING`], `commit` not run): a deletion runs, or one began since `since`
    /// (the deletion count the replacement read when it started, [`Account::deletion_epoch`]).
    /// [`Account::begin_account_deletion`] marks a deletion under `acctSave` and the deletion samples the view only
    /// after that, so either this commit happened before that sample or it is refused here (Go's `replaceMesh` has no
    /// such check: a code join confirmed before a deletion began, `codejoin.go:464,689-706`, still replaces the mesh
    /// `account.go:1973` sampled). Then `commit` publishes the new mesh, then (when
    /// it succeeded) bump `acctGen`, clear the phone account admissions, clear the account room key and revoke every
    /// temporary web session (the clients lane's `revoke_all_temp_web` also closes the temporary web clients, Go's
    /// `closeTempWebClients(nil)`), and close (4401) every browser admitted by an account assertion
    /// (`closeAccountVerifiedClients`, `clients.go:647-652`): an account-verified browser was admitted for the old
    /// mesh's account, and Go leaves it open across a replacement (`ops.go:312-323`; the clients lane's account epoch
    /// stops only handshakes not yet registered), so this port closes it with the old mesh. Then, outside the lock,
    /// clear the pending book. Failures of the steps are logged with Go's texts. Lock order as Go's
    /// (`acctSave -> meshMu`): no commit closure takes `acct_save`.
    pub(crate) fn replace_mesh_fenced(
        &self,
        since: u64,
        commit: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<(), String> {
        let clients = self.hooks().clients().cloned();
        {
            let _save = self.acct_save();
            if self.is_account_deleting() || self.deletion_epoch() != since {
                return Err(ACCOUNT_DELETING.into());
            }
            commit()?;
            self.bump_acct_gen_locked();
            if let Some(c) = &clients {
                c.clear_phone_admits();
                if let Err(e) = c.clear_room_keys() {
                    self.core
                        .log(&format!("replaceMesh clear account room key: {e}"));
                }
                if let Err(e) = c.revoke_all_temp_web(self.core.now_ms()) {
                    self.core
                        .log(&format!("replaceMesh revoke temp web sessions: {e}"));
                }
                c.close_account_verified_clients();
            }
        }
        if let Err(e) = self.pending_clear_all() {
            self.core.log(&format!("replaceMesh clear pending: {e}"));
        }
        Ok(())
    }

    /// `leave`'s account steps (`ops.go:118-137`): with a bound view, the login service's `Forget` of this node;
    /// with a push revoker, the revocation of this node's devices (its node id and the cached push devices). Each is
    /// bounded by [`LEAVE_STEP_TIMEOUT`]; failures are logged.
    pub(crate) async fn leave_account_steps(&self) {
        let node_id = self.core.keys().node_id.clone();
        let login_url = self
            .core
            .view()
            .account
            .as_ref()
            .map(|b| b.login_url.clone());
        if let Some(url) = login_url
            && let Err(e) = self.leave_forget(&url, &node_id).await
        {
            self.core.log(&format!("login forget on leave: {e}"));
        }
        if self.opts.local.on_push_revoke.is_some() {
            let mut devs = vec![node_id];
            let cached = self.local.cell.with(|i| {
                i.local_acct
                    .as_ref()
                    .map(|s| s.push_device_ids.clone())
                    .unwrap_or_default()
            });
            for id in cached {
                if !devs.contains(&id) {
                    devs.push(id);
                }
            }
            let ctx = Ctx::background().with_timeout(LEAVE_STEP_TIMEOUT);
            self.notify_push_revoke_for_devices(&ctx, &devs).await;
        }
    }

    /// `login.New(loginURL).Forget(ctx, d.id, d.nodeID, d.now())` under a 10 s context; the admission options'
    /// forget when a test set one.
    async fn leave_forget(&self, login_url: &str, node_id: &str) -> Result<(), String> {
        let now_ms = self.core.now_ms();
        if let Some(f) = &self.opts.admission.forget {
            return match tokio::time::timeout(
                LEAVE_STEP_TIMEOUT,
                f.forget(self, login_url, node_id, now_ms),
            )
            .await
            {
                Ok(r) => r.map_err(|e| e.to_string()),
                Err(_) => Err("context deadline exceeded".into()),
            };
        }
        let ctx = Ctx::background().with_timeout(LEAVE_STEP_TIMEOUT);
        let now = UNIX_EPOCH + Duration::from_millis(u64::try_from(now_ms).unwrap_or(0));
        Client::new(login_url)
            .forget(&ctx, &self.id, node_id, now)
            .await
            .map_err(|e| e.to_string())
    }
}
