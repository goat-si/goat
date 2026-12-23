//! Joining the account's existing mesh from a fresh sign-in (`account_join.go:410-955`): the T1-T4 fail-closed flow
//! that never registers the old solo mesh, never writes the local account state or claims an owner lineage before the
//! account's mesh replaced it, and reports every state in `AccountMeshJoinStatus`.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::sync::{Arc, Mutex};

use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::login::ASSERTION_SKEW_SECS;
use goat2_pen_proto::mesh::record::Record;
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_proto::strictjson::Value;
use goat2_pen_store::account_state::LOGIN_FILE;
use goat2_pen_store::mesh_file::MeshFile;
use tokio::time::Instant;
use zeroize::{Zeroize as _, Zeroizing};

use super::flights::Redeemed;
use super::login::{AccountLoginResult, build_local_account_state, under};
use super::meshsync::check_joined;
use super::race::{JoinFail, Reach};
use super::seams::LoginErr;
use super::status::{
    AccountMeshJoinStatus, FLEET_RESET_HELP_URL, count, join_status, sanitize_account_join_error,
    solo_mesh_blocker_message,
};
use super::verdict::{JoinFacts, REFUSAL_BINDING_MISMATCH, REFUSAL_OTHER, Verdict, judge_join};
use crate::account::Account;
use crate::account::admission::AccountOutcome;
use crate::account::client::{ClientError, OfferedMember, Sentinel, Token};
use crate::account::local::{LocalAccountState, entitlement_refuses_relay};

/// The error of a join that would replace the mesh on a node without the membership lane (Go always has it).
const MEMBERSHIP_ABSENT: &str =
    "account join: this node has no membership lane to adopt the account's mesh";

/// A copy of the token a join flow keeps; its secrets are zeroed when the flow ends (`cloneTokenSecrets`).
pub(crate) struct TokenCopy(pub(crate) Token);

impl Drop for TokenCopy {
    fn drop(&mut self) {
        if let Some(a) = self.0.assertion.as_mut() {
            a.body.zeroize();
            a.sig.zeroize();
        }
    }
}

impl TokenCopy {
    pub(crate) fn target(&self) -> &str {
        self.0.mesh.as_ref().map_or("", |m| m.mesh_id.as_str())
    }
    pub(crate) fn members(&self) -> &[OfferedMember] {
        self.0
            .mesh
            .as_ref()
            .and_then(|m| m.members.as_deref())
            .unwrap_or(&[])
    }
    /// The assertion's expiry (s); none counts as expired.
    pub(crate) fn exp(&self) -> i64 {
        self.0.assertion.as_ref().map_or(0, |a| a.claims.exp)
    }
}

/// What a join flow carries from the sign-in that started it.
pub(crate) struct Flow {
    pub join_gen: u64,
    pub start_mesh: String,
    pub has_host_phones: bool,
    pub tok: TokenCopy,
    pub prov: String,
    pub login_url: String,
    /// The account deletion count read with `join_gen` under `acct_save` (`Account::deletion_epoch`): the
    /// replacement's fence refuses the join when a deletion began since.
    pub deletions: u64,
}

impl Account {
    /// `checkJoinNotAborted`.
    pub(crate) fn check_join_not_aborted(
        &self,
        ctx: &Cancel,
        join_gen: u64,
    ) -> Result<(), LoginErr> {
        if ctx.is_cancelled() || !self.acct_join_gen_current(join_gen) {
            return Err(LoginErr::Forgotten);
        }
        self.check_no_deletion()
    }

    /// `setLocalAccountStateIfJoinGen`: the local state only while `join_gen` is still the join generation (no sign-out,
    /// deletion or newer sign-in since).
    pub(crate) fn set_local_account_state_if_join_gen(
        &self,
        ctx: &Cancel,
        st: &LocalAccountState,
        join_gen: u64,
    ) -> Result<(), LoginErr> {
        {
            let _save = self
                .shared
                .acct_save
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if ctx.is_cancelled() || !self.acct_join_gen_current(join_gen) {
                return Err(LoginErr::Forgotten);
            }
            self.check_no_deletion()?;
        }
        let guard = || {
            if !self.acct_join_gen_current(join_gen) {
                return Err(LoginErr::Forgotten);
            }
            if let Ok(Some(i)) = self.joiner.seams.load_delete_intent(self)
                && !i.remote_deleted
            {
                return Err(LoginErr::account_deleting());
            }
            Ok(())
        };
        self.joiner
            .seams
            .set_local_account_state_guarded(self, ctx, st, &guard)
    }

    /// `accountJoinRelays`: the configured, learned and (when eligible) fallback relays.
    pub(crate) fn account_join_relays(&self) -> Vec<String> {
        match self.hooks.links() {
            Some(l) => {
                let p = l.relay_plan(&self.core);
                p.configured
                    .into_iter()
                    .chain(p.learned)
                    .chain(p.fallback)
                    .collect()
            }
            None => self.core.config().relay_list(),
        }
    }

    /// `accountJoinRelayContext`: a token the relays allow, else the first one there is (the onboarding token).
    pub(crate) fn account_join_relay_entitlement(&self, fresh: &str) -> Option<String> {
        let saved = self.joiner.seams.entitlement_token(self);
        let mut fallback = None;
        for tok in [fresh, saved.as_str()] {
            let tok = tok.trim();
            if tok.is_empty() {
                continue;
            }
            if !entitlement_refuses_relay(tok) {
                return Some(tok.to_owned());
            }
            if fallback.is_none() {
                fallback = Some(tok.to_owned());
            }
        }
        fallback
    }

    /// The reach of a join attempt bounded by `deadline`.
    pub(crate) fn join_reach(&self, ctx: &Cancel, tok: &Token, deadline: Option<Instant>) -> Reach {
        Reach {
            relays: self.account_join_relays(),
            entitlement: self.account_join_relay_entitlement(&tok.entitlement),
            cancel: ctx.clone(),
            deadline,
        }
    }

    fn fp(&self) -> String {
        self.id.fingerprint()
    }

    /// `setJoinRefused`: records the refusal `code` as the end of join generation `join_gen`.
    pub(crate) fn set_refused(
        &self,
        join_gen: u64,
        start: &str,
        target: &str,
        reason: &str,
        (code, denied_until_ms): (&str, i64),
    ) {
        self.set_account_join_status_for_gen(
            join_gen,
            Some(AccountMeshJoinStatus {
                reason: sanitize_account_join_error(reason),
                can_retry: true,
                refusal_code: code.into(),
                denied_until_ms,
                ..join_status("refused", start, target, &self.fp())
            }),
        );
    }

    pub(crate) fn set_conflict(&self, join_gen: u64, blocker: &str, target: &str) {
        self.set_account_join_status_for_gen(
            join_gen,
            Some(AccountMeshJoinStatus {
                blocker: blocker.into(),
                reason: solo_mesh_blocker_message(blocker, target),
                ..join_status(
                    "conflict_non_solo",
                    &self.core.view().mesh_id,
                    target,
                    &self.fp(),
                )
            }),
        );
    }

    fn answer(&self, mut res: AccountLoginResult, st: Option<AccountMeshJoinStatus>) -> Redeemed {
        let join = st.is_none();
        if let Err(e) = self.fill_status(&mut res, join) {
            return (res, true, Some(e));
        }
        if st.is_some() {
            res.mesh_join = st;
        }
        (res, true, None)
    }

    /// `startAccountJoinFlow`: `redeemDeviceCode`'s branch when the token names an existing mesh other than this
    /// node's. It never falls back to registering the old solo mesh.
    pub(crate) async fn start_account_join_flow(
        &self,
        ctx: &Cancel,
        res: AccountLoginResult,
        tok: &Token,
        prov: &str,
        login_url: &str,
        has_host_phones: bool,
    ) -> Redeemed {
        if let Err(e) = self.check_not_deleting_or_forgotten(ctx) {
            return (res, true, Some(e));
        }
        let start_mesh = self.core.view().mesh_id.clone();
        let fp = self.fp();
        let target = tok
            .mesh
            .as_ref()
            .map(|m| m.mesh_id.clone())
            .unwrap_or_default();
        let facts = JoinFacts::of(tok, &self.id.node_id());
        let listed = facts.listed_hosts;
        // T2 fail closed before touching any state or dialing a member.
        let blocker = self.solo_mesh_blocker(&start_mesh, has_host_phones);
        if !blocker.is_empty() {
            let mut st = AccountMeshJoinStatus {
                blocker: blocker.into(),
                reason: solo_mesh_blocker_message(blocker, &target),
                ..join_status("conflict_non_solo", &start_mesh, &target, &fp)
            };
            facts.stamp(&mut st);
            {
                // A newer sign-in ends the older one, also when it goes no further itself.
                let _save = self.acct_save();
                if let Err(e) = self.check_not_deleting_or_forgotten(ctx) {
                    return (res, true, Some(e));
                }
                self.cancel_account_join_non_blocking(true);
                self.set_account_join_status(Some(st.clone()));
            }
            return self.answer(res, Some(st));
        }
        // A fresh generation, claimed under acctSave so a concurrent sign-out or deletion orders strictly with it.
        let worker = self.joiner.run.child();
        let (join_gen, deletions) = {
            let _save = self
                .shared
                .acct_save
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Err(e) = self.check_not_deleting_or_forgotten(ctx) {
                worker.cancel();
                return (res, true, Some(e));
            }
            let join_gen = self.claim_account_join(
                worker.clone(),
                facts,
                join_status("joining", &start_mesh, &target, &fp),
            );
            self.hold_sign_in(join_gen, tok, prov, login_url, None);
            (join_gen, self.deletion_epoch())
        };
        let flow = Flow {
            join_gen,
            start_mesh: start_mesh.clone(),
            has_host_phones,
            tok: TokenCopy(tok.clone()),
            prov: prov.to_owned(),
            login_url: login_url.to_owned(),
            deletions,
        };
        // No registered machine listed (phones admit nobody): an honest waiting state, never a solo registration (T3).
        if listed == 0 {
            let st = AccountMeshJoinStatus {
                expires_at: flow.tok.exp() * 1000,
                reason: format!(
                    "Your account's fleet {target} lists no other machines. Sign in on one of its machines, or email GOAT support ({FLEET_RESET_HELP_URL}) to reset the account's fleet, then sign in again."
                ),
                can_retry: true,
                requires_sign_in: true,
                ..join_status("waiting_for_online_member", &start_mesh, &target, &fp)
            };
            let st = self.publish_join_status(join_gen, st);
            worker.cancel();
            return self.answer(res, Some(st));
        }
        let attempt = worker.child();
        let deadline = Instant::now() + self.joiner.opts.initial_wait();
        let (out, by) = {
            let fut = self.run_account_join_attempt(&attempt, deadline, &flow);
            tokio::pin!(fut);
            // Only the caller's cancel (not its deadline) ends the attempt early.
            tokio::select! {
                x = &mut fut => x,
                () = ctx.cancelled() => {
                    attempt.cancel();
                    fut.await
                }
            }
        };
        attempt.cancel();
        if let Err(e) = self.check_join_not_aborted(&worker, join_gen) {
            worker.cancel();
            return (res, true, Some(e));
        }
        match out {
            Ok(o) if o.queued_id.is_empty() => {
                // An unlocked mesh admitted this node at once: finish the join, replace the mesh, finalize.
                let r = self
                    .adopt_and_finalize_joined_mesh(&worker, &flow, &o.mesh_id, &o.records)
                    .await;
                match r {
                    Err(e) if e == LoginErr::Forgotten || e.is(Sentinel::AccountDeleting) => {
                        worker.cancel();
                        (res, true, Some(e))
                    }
                    // Admitted, but its copy of the records is still to be confirmed by a machine that did not take
                    // part yet.
                    Err(e) if !self.join_ended() => self.wait_as_member(
                        res,
                        worker,
                        flow,
                        by,
                        &sanitize_account_join_error(&e.to_string()),
                    ),
                    // A blocker or a refusal already set its status; nothing registers the solo mesh.
                    _ => {
                        worker.cancel();
                        self.answer(res, None)
                    }
                }
            }
            Ok(o) => {
                // A locked mesh queued the request on `by`: wait for its approval in the background.
                let deadline_ms = self.now_ms() + self.joiner.opts.patience().as_millis() as i64;
                let st = self.pending_approval_status(&start_mesh, &target, &fp, &o, deadline_ms);
                self.set_queued_target_for_gen(join_gen, &by, &flow.tok.0.entitlement);
                let st = self.publish_join_status(join_gen, st);
                self.spawn_worker(worker, flow, move |a, w, f| {
                    Box::pin(async move {
                        a.run_pending_approval_worker(&w, &f, &by, deadline_ms)
                            .await
                    })
                });
                self.answer(res, Some(st))
            }
            Err(e) => {
                let verdict = judge_join(&e, self.now_ms());
                if let Verdict::Refused {
                    code,
                    denied_until_ms,
                } = verdict
                {
                    // A member's explained refusal or a mismatch: never a solo registration.
                    self.set_refused(
                        join_gen,
                        &start_mesh,
                        &target,
                        &e.to_string(),
                        (code, denied_until_ms),
                    );
                    worker.cancel();
                    return self.answer(res, None);
                }
                if verdict == Verdict::AlreadyMember {
                    // Issue #4252: admitted by an earlier attempt; fetch the members' records as a member.
                    if let Ok(s) = self.sync_as_member_once(&worker, &by, &flow.tok).await
                        && (self
                            .adopt_store_and_finalize_joined_mesh(&worker, &flow, s)
                            .await
                            .is_ok()
                            || self.join_ended())
                    {
                        worker.cancel();
                        return self.answer(res, None);
                    }
                    return self.wait_as_member(
                        res,
                        worker,
                        flow,
                        by,
                        "This machine is already a member of your fleet; waiting to sync from an online machine.",
                    );
                }
                // T3: no member online yet, or one that went away before it answered; retry in the background until
                // the assertion expires.
                let exp_ms = flow.tok.exp() * 1000;
                let st = AccountMeshJoinStatus {
                    expires_at: exp_ms,
                    can_retry: true,
                    ..join_status("waiting_for_online_member", &start_mesh, &target, &fp)
                };
                let st = self.publish_join_status(join_gen, st);
                self.spawn_worker(worker, flow, move |a, w, f| {
                    Box::pin(async move { a.run_waiting_online_worker(&w, &f, exp_ms).await })
                });
                self.answer(res, Some(st))
            }
        }
    }

    /// Goes on in the background as a machine the mesh already admitted (`waitAsMember`): only its own copy of the
    /// records is still to come, or to be confirmed by the machines that did not take part yet.
    fn wait_as_member(
        &self,
        res: AccountLoginResult,
        worker: Cancel,
        flow: Flow,
        by: OfferedMember,
        reason: &str,
    ) -> Redeemed {
        let deadline_ms = self.now_ms() + self.joiner.opts.patience().as_millis() as i64;
        let st = AccountMeshJoinStatus {
            expires_at: deadline_ms,
            reason: reason.into(),
            can_retry: true,
            ..join_status(
                "waiting_for_online_member",
                &flow.start_mesh,
                flow.tok.target(),
                &self.fp(),
            )
        };
        let st = self.publish_join_status(flow.join_gen, st);
        self.spawn_worker(worker, flow, move |a, w, f| {
            Box::pin(async move { a.run_sync_as_member_worker(&w, &f, &by, deadline_ms).await })
        });
        self.answer(res, Some(st))
    }

    /// `runAccountJoinAttempt`.
    pub(crate) async fn run_account_join_attempt(
        &self,
        ctx: &Cancel,
        deadline: Instant,
        flow: &Flow,
    ) -> (Result<AccountOutcome, JoinFail>, OfferedMember) {
        let none = OfferedMember::default();
        if let Err(e) = self.check_join_not_aborted(ctx, flow.join_gen) {
            return (Err(JoinFail::Other(e.to_string())), none);
        }
        let blocker = self.solo_mesh_blocker(&flow.start_mesh, flow.has_host_phones);
        if !blocker.is_empty() {
            return (
                Err(JoinFail::Other(format!("non-solo mesh: {blocker}"))),
                none,
            );
        }
        let reach = self.join_reach(ctx, &flow.tok.0, Some(deadline));
        if reach.relays.is_empty() {
            return (
                Err(JoinFail::Other(
                    "no relays configured to reach your account fleet".into(),
                )),
                none,
            );
        }
        let name = self.joiner.seams.node_name(self);
        let (out, by) = self
            .account_join(
                &reach,
                &name,
                flow.tok.0.assertion.as_ref(),
                flow.tok.members(),
            )
            .await;
        match out {
            Ok(o) if o.mesh_id != flow.tok.target() => {
                let e = format!(
                    "member {} offered mesh {}, but your account is registered with {}",
                    by.name,
                    o.mesh_id,
                    flow.tok.target()
                );
                (
                    Err(JoinFail::Own {
                        code: REFUSAL_BINDING_MISMATCH,
                        msg: e,
                    }),
                    by,
                )
            }
            other => (other, by),
        }
    }

    /// `syncAsMemberOnce`: `SyncApproved` with `first`, then every other offered member, each bounded.
    pub(crate) async fn sync_as_member_once(
        &self,
        ctx: &Cancel,
        first: &OfferedMember,
        tok: &TokenCopy,
    ) -> Result<RecordSet, JoinFail> {
        let mut order: Vec<&OfferedMember> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        if !first.node_id.is_empty() {
            order.push(first);
            seen.insert(first.node_id.as_str());
        }
        let me = self.id.node_id();
        for m in tok.members() {
            if !seen.contains(m.node_id.as_str()) && m.node_id != me && m.is_host() {
                order.push(m);
                seen.insert(m.node_id.as_str());
            }
        }
        let mut last = None;
        for m in order {
            let reach = self.join_reach(
                ctx,
                &tok.0,
                Some(Instant::now() + super::status::ACCOUNT_JOIN_SYNC_TIMEOUT),
            );
            match self.sync_approved(&reach, m, tok.target()).await {
                Ok(s) => return Ok(s),
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or(JoinFail::NoMemberOnline))
    }

    /// `adoptAndFinalizeJoinedMesh`: the records an unlocked mesh served, checked, then adopted.
    pub(crate) async fn adopt_and_finalize_joined_mesh(
        &self,
        ctx: &Cancel,
        flow: &Flow,
        mesh_id: &str,
        records: &[Record],
    ) -> Result<(), LoginErr> {
        let s = match check_joined(
            self.core.channel(),
            &self.id.sign_pub_b64(),
            mesh_id,
            records,
        ) {
            Ok(s) => s,
            Err(e) => {
                // Records that do not verify are not the mesh this sign-in is for.
                self.set_refused(
                    flow.join_gen,
                    &flow.start_mesh,
                    flow.tok.target(),
                    &e,
                    (REFUSAL_OTHER, 0),
                );
                return Err(LoginErr::Other(e));
            }
        };
        self.adopt_store_and_finalize_joined_mesh(ctx, flow, s)
            .await
    }

    /// `adoptStoreAndFinalizeJoinedMesh`: `FinishJoin`, then T2 and T4 again under the admission lock right before the
    /// mesh is replaced, then `finalizeJoinedAccount`.
    pub(crate) async fn adopt_store_and_finalize_joined_mesh(
        &self,
        ctx: &Cancel,
        flow: &Flow,
        s: RecordSet,
    ) -> Result<(), LoginErr> {
        self.check_join_not_aborted(ctx, flow.join_gen)?;
        let target = flow.tok.target();
        let reach = self.join_reach(ctx, &flow.tok.0, None);
        let Some(refusers) = self.join_refusers(flow.join_gen) else {
            return Err(LoginErr::Forgotten);
        };
        let s = Mutex::new(s);
        let (_, _, finished) = self
            .finish_join(
                &reach,
                &s,
                flow.tok.members(),
                flow.tok.0.assertion.as_ref(),
                &refusers,
            )
            .await;
        if let Err(e) = finished {
            // Only a final verdict is written: the callers go on trying otherwise.
            if let Verdict::Refused {
                code,
                denied_until_ms,
            } = judge_join(&e, self.now_ms())
            {
                self.set_refused(
                    flow.join_gen,
                    &flow.start_mesh,
                    target,
                    &e.to_string(),
                    (code, denied_until_ms),
                );
                return Err(LoginErr::Other(e.to_string()));
            }
            let names = refusers.names();
            if names.is_empty() {
                return Err(LoginErr::Other(e.to_string()));
            }
            return Err(LoginErr::Other(format!(
                "{} refuses this machine. Trying again; if it was removed from your account, sign in again to read the current list",
                names.join(", ")
            )));
        }
        let s = s.into_inner().unwrap_or_else(|e| e.into_inner());
        let Some(m) = self.hooks.membership() else {
            return Err(LoginErr::Other(MEMBERSHIP_ABSENT.into()));
        };
        // The outgoing join barrier with its drain of account admissions under way (bounded by the flight's ctx, as
        // account_join.go:806 and outgoing.go:16-33), then T2 and T4 again under the admission lock right before the
        // replacement. P2-B runs the drain inside its barrier once the lane's drain is set on it (the wiring); on a
        // membership without it the drain is this lane's own call, so it runs exactly once either way.
        let end = m.begin_outgoing_join(Some(ctx)).await.map_err(|e| {
            if e == crate::membership::ERR_CONTEXT_CANCELED {
                LoginErr::Canceled
            } else {
                LoginErr::Other(e)
            }
        })?;
        if !m.drains_account_admissions() && self.drain_account_admissions(Some(ctx)).await.is_err()
        {
            drop(end);
            return Err(LoginErr::Canceled);
        }
        let admit = m.admit.lock().await;
        if let Err(e) = self.check_join_not_aborted(ctx, flow.join_gen) {
            drop(admit);
            drop(end);
            return Err(e);
        }
        let blocker = self.solo_mesh_blocker(&flow.start_mesh, flow.has_host_phones);
        if !blocker.is_empty() {
            drop(admit);
            drop(end);
            self.set_conflict(flow.join_gen, blocker, target);
            return Err(LoginErr::Other(format!("non-solo mesh: {blocker}")));
        }
        let mut name = self.joiner.seams.node_name(self);
        let view = s.compute_view();
        if let Some(me) = view.members.get(&self.id.sign_pub_b64())
            && !me.name.is_empty()
        {
            name.clone_from(&me.name);
        }
        // The verified joined set, checked again as the one mesh.json will hold.
        let persisted = check_joined(
            self.core.channel(),
            &self.id.sign_pub_b64(),
            &s.mesh_id,
            &s.records(),
        );
        let set = match persisted {
            Ok(set) => set,
            Err(e) => {
                drop(admit);
                drop(end);
                return Err(LoginErr::Other(e));
            }
        };
        let mesh_id = set.mesh_id.clone();
        let replaced =
            self.joiner
                .seams
                .replace_mesh(self, MeshFile::new(set), &name, flow.deletions);
        drop(admit);
        drop(end);
        if let Err(e) = replaced {
            if self.core.view().mesh_id != mesh_id {
                return Err(LoginErr::Other(e));
            }
            // This machine is in the mesh already; only what comes after the swap (its config) was not saved.
            self.core.log(&format!("account join: {e}"));
        }
        // Only now, with the admission lock and the joining-out state released: the lineage, the registration and the
        // local state, against the joined mesh.
        self.finalize_joined_account(ctx, flow, &mesh_id, view.members.len())
            .await
    }

    /// `finalizeJoinedAccount`.
    pub(crate) async fn finalize_joined_account(
        &self,
        ctx: &Cancel,
        flow: &Flow,
        joined: &str,
        member_count: usize,
    ) -> Result<(), LoginErr> {
        self.check_join_not_aborted(ctx, flow.join_gen)?;
        let tok = &flow.tok.0;
        let mut local = build_local_account_state(tok, &flow.prov, &flow.login_url);
        // The owner lineage of a re-sign-up uses the joined mesh, never the discarded solo one.
        if let Err(e) = self.claim_next_lineage(&tok.account.sub, joined) {
            self.set_account_join_status_for_gen(
                flow.join_gen,
                Some(AccountMeshJoinStatus {
                    reason: sanitize_account_join_error(&e.to_string()),
                    refusal_code: REFUSAL_OTHER.into(),
                    ..join_status("refused", joined, joined, &self.fp())
                }),
            );
            return Err(e);
        }
        self.check_join_not_aborted(ctx, flow.join_gen)?;
        // A slow approval may outlive the assertion: the mesh stays replaced and the registration waits for the next
        // sign-in.
        let mut pending = false;
        let expired = self.now_ms() / 1000 >= flow.tok.exp() + ASSERTION_SKEW_SECS;
        if expired {
            pending = true;
        } else {
            let seams = &self.joiner.seams;
            match under(
                ctx,
                seams.register_with_result(self, &flow.login_url, tok.assertion.as_ref(), joined),
            )
            .await
            {
                Err(e) if e.is(Sentinel::AssertionUsed) => {
                    if let Some(ent) = self
                        .refreshed(ctx, &flow.login_url, &local.account_id)
                        .await
                    {
                        local.entitlement_raw = ent;
                    }
                }
                Err(LoginErr::Client(ClientError::Http(ref h)))
                    if h.status == 410 || h.body.to_lowercase().contains("expired") =>
                {
                    pending = true;
                }
                Err(e) => {
                    // Already a verified member of the joined mesh: defer the registration, never roll back.
                    self.core
                        .log(&format!("account join register deferred: {e}"));
                    pending = true;
                }
                Ok(r) => {
                    let ent = r.entitlement.trim();
                    if !ent.is_empty() {
                        local.entitlement_raw = Zeroizing::new(ent.as_bytes().to_vec());
                    } else if !self.allows_relay(&local.entitlement_raw)
                        && let Some(ent) = self
                            .refreshed(ctx, &flow.login_url, &local.account_id)
                            .await
                    {
                        local.entitlement_raw = ent;
                    }
                }
            }
        }
        self.set_local_account_state_if_join_gen(ctx, &local, flow.join_gen)?;
        // login.json's non-secret metadata for the CLI, best effort.
        let meta = Value::map(vec![
            ("loginUrl".into(), Value::str(&flow.login_url)),
            ("sub".into(), Value::str(&tok.account.sub)),
            ("email".into(), Value::str(&tok.account.email)),
            ("meshId".into(), Value::str(joined)),
        ]);
        let _ = self.core.home().write_json(LOGIN_FILE, &meta, 0o600);
        self.clear_fleet_displaced();
        self.joiner.seams.poke_entitlement_refresh(self);
        if let Some(me) = self.joiner.me() {
            tokio::spawn(async move { me.joiner.seams.push_all(&me).await });
        }
        self.set_account_join_status_for_gen(
            flow.join_gen,
            Some(AccountMeshJoinStatus {
                member_count: count(member_count),
                registration_pending: pending,
                ..join_status("joined", joined, joined, &self.fp())
            }),
        );
        Ok(())
    }

    /// `d.spawn` of a join worker: it runs on the daemon's runtime with its own handle to this node; the worker's
    /// cancel ends when it returns, and the token copy is zeroed with it.
    fn spawn_worker(
        &self,
        worker: Cancel,
        flow: Flow,
        run: impl FnOnce(Arc<Account>, Cancel, Flow) -> futures_util::future::BoxFuture<'static, ()>
        + Send
        + 'static,
    ) {
        let Some(me) = self.joiner.me() else {
            worker.cancel();
            return;
        };
        tokio::spawn(async move {
            run(me, worker.clone(), flow).await;
            worker.cancel();
        });
    }
}
