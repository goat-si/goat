//! The account join's background workers (`account_join.go:957-1155`): waiting for a locked mesh's approval, for a
//! member to come online, and for a sync as a member that was already admitted. Each retries every `AccountJoinRetry`
//! until its deadline, stops at once when its generation is replaced, the daemon stops, a sign-out or a deletion
//! begins, and reports a blocker or the expiry in the status.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::sync::Arc;

use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::mesh::b64::decode_key;
use goat2_pen_proto::wire::close_code;
use tokio::time::Instant;

use super::join_flow::Flow;
use super::race::{JoinFail, join_fail};
use super::status::{ACCOUNT_CHECK_PENDING_TIMEOUT, AccountMeshJoinStatus, join_status};
use super::verdict::{REFUSAL_DENIED, Verdict, clamp_denied_until, judge_join};
use crate::account::Account;
use crate::account::admission::{DENIED, PendingStatus};
use crate::account::client::OfferedMember;

/// `accountJoinMaxBackoff` caps the doubling of the retry interval after attempts whose answer was lost.
const MAX_BACKOFF: u32 = 3;

/// The outcome of one retry of a worker.
enum Step {
    /// The worker is done (joined, a blocker, a refusal, or aborted).
    Stop,
    /// Try again after the retry interval.
    Again,
}

impl Account {
    /// Sleeps one retry interval; false when the worker's context ended first.
    async fn retry_wait(&self, ctx: &Cancel) -> bool {
        self.retry_wait_after(ctx, 0).await
    }

    /// [`Account::retry_wait`] with the interval doubled `lost` times.
    async fn retry_wait_after(&self, ctx: &Cancel, lost: u32) -> bool {
        tokio::select! {
            () = ctx.cancelled() => false,
            () = tokio::time::sleep(self.joiner.opts.retry() * 2u32.pow(lost)) => true,
        }
    }

    /// The checks at the start of each retry: aborted, or a blocker (reported).
    fn retry_blocked(&self, ctx: &Cancel, flow: &Flow) -> bool {
        if self.check_join_not_aborted(ctx, flow.join_gen).is_err() {
            return true;
        }
        let blocker = self.solo_mesh_blocker(&flow.start_mesh, flow.has_host_phones);
        if !blocker.is_empty() {
            self.set_conflict(flow.join_gen, blocker, flow.tok.target());
            return true;
        }
        false
    }

    fn set_expired(&self, flow: &Flow, expires_at: i64, reason: &str) {
        self.set_account_join_status_for_gen(
            flow.join_gen,
            Some(AccountMeshJoinStatus {
                expires_at,
                reason: reason.into(),
                can_retry: true,
                requires_sign_in: true,
                ..join_status(
                    "expired",
                    &flow.start_mesh,
                    flow.tok.target(),
                    &self.id.fingerprint(),
                )
            }),
        );
    }

    /// `runPendingApprovalWorker`: syncs with `by` until a member approved this node (then adopts the mesh) or the
    /// patience (`deadline_ms`) runs out.
    pub(crate) async fn run_pending_approval_worker(
        &self,
        ctx: &Cancel,
        flow: &Flow,
        by: &OfferedMember,
        deadline_ms: i64,
    ) {
        // The question runs beside the syncs, which can take minutes each. A denial ends both.
        let ctx = ctx.child();
        let syncs = async {
            self.sync_until_approved(&ctx, flow, by, deadline_ms).await;
            ctx.cancel();
        };
        tokio::join!(syncs, self.watch_pending_request(&ctx, flow, by));
    }

    /// `watchPendingRequest`: asks `by`, the member that queued this machine, what became of the request. A denial ends
    /// the flow (and cancels `ctx`) at once instead of after the patience runs out, and a challenge burned by a sign-out
    /// there is replaced. Any other answer, or none, leaves the syncs to find out; a member that does not know the
    /// question is not asked again.
    async fn watch_pending_request(&self, ctx: &Cancel, flow: &Flow, by: &OfferedMember) {
        loop {
            tokio::select! {
                () = ctx.cancelled() => return,
                () = tokio::time::sleep(self.joiner.opts.check_pending()) => {}
            }
            let answer = tokio::select! {
                () = ctx.cancelled() => return,
                x = self.check_pending_once(flow, by) => x,
            };
            if self.check_join_not_aborted(ctx, flow.join_gen).is_err() {
                return;
            }
            match answer {
                Err(JoinFail::Refused { reason, .. }) if reason == "expected an assertion" => {
                    return;
                }
                Err(_) => {}
                Ok(PendingStatus::Denied { until_ms }) => {
                    self.set_refused(
                        flow.join_gen,
                        &flow.start_mesh,
                        flow.tok.target(),
                        DENIED,
                        (REFUSAL_DENIED, clamp_denied_until(until_ms, self.now_ms())),
                    );
                    ctx.cancel();
                    return;
                }
                Ok(PendingStatus::Queued { qr_stale: false }) => {}
                Ok(PendingStatus::Queued { qr_stale: true }) => {
                    let refreshed = tokio::select! {
                        () = ctx.cancelled() => return,
                        x = self.account_join_qr_refresh() => x,
                    };
                    if let Err(e) = refreshed {
                        self.core.log(&format!(
                            "account join QR refresh ({}): {e}; trying again",
                            by.name
                        ));
                    }
                }
            }
        }
    }

    /// `checkPendingOnce`.
    async fn check_pending_once(
        &self,
        flow: &Flow,
        by: &OfferedMember,
    ) -> Result<PendingStatus, JoinFail> {
        let Some(noise) = decode_key(&by.noise_pub) else {
            return Err(JoinFail::Other("invalid approver member keys".into()));
        };
        let deadline = Instant::now() + ACCOUNT_CHECK_PENDING_TIMEOUT;
        let ask = async {
            let ent = self.account_join_relay_entitlement(&flow.tok.0.entitlement);
            let link = self
                .joiner
                .dialer
                .open_account(
                    self.dial_ctx(),
                    &self.joiner.identity,
                    &self.account_join_relays(),
                    ent.as_deref(),
                    &by.node_id,
                    noise,
                    &self.joiner.seams.node_name(self),
                    &self.joiner.run,
                )
                .await
                .map_err(JoinFail::Session)?;
            let out = self
                .joiner
                .seams
                .check_pending(self, Arc::clone(&link), deadline)
                .await;
            link.close(close_code::NORMAL).await;
            out.map_err(join_fail)
        };
        tokio::time::timeout_at(deadline, ask)
            .await
            .unwrap_or(Err(JoinFail::DeadlineExceeded))
    }

    async fn sync_until_approved(
        &self,
        ctx: &Cancel,
        flow: &Flow,
        by: &OfferedMember,
        deadline_ms: i64,
    ) {
        while self.now_ms() < deadline_ms {
            if !self.retry_wait(ctx).await || self.retry_blocked(ctx, flow) {
                return;
            }
            match self.sync_as_member_once(ctx, by, &flow.tok).await {
                Ok(s) => {
                    if self
                        .adopt_store_and_finalize_joined_mesh(ctx, flow, s)
                        .await
                        .is_ok()
                    {
                        return;
                    }
                    // Another outgoing join may have run meanwhile: retry until the deadline unless the flow ended.
                    if self.join_ended() {
                        return;
                    }
                }
                Err(JoinFail::NotApproved) => {}
                Err(e) => self.core.log(&format!(
                    "account join approval sync ({}): {e}; retrying",
                    by.name
                )),
            }
        }
        self.set_expired(
            flow,
            0,
            "No machine approved this request in time. Sign in again to send a fresh request.",
        );
    }

    /// `runWaitingOnlineWorker`: retries the join until a member answers or the assertion expires (`exp_ms`).
    pub(crate) async fn run_waiting_online_worker(&self, ctx: &Cancel, flow: &Flow, exp_ms: i64) {
        let fp = self.id.fingerprint();
        let target = flow.tok.target().to_owned();
        let mut lost = 0; // attempts in a row that reached a member and lost its answer
        while self.now_ms() < exp_ms {
            if !self.retry_wait_after(ctx, lost).await || self.retry_blocked(ctx, flow) {
                return;
            }
            let attempt = ctx.child();
            let deadline = Instant::now() + self.joiner.opts.initial_wait();
            let (out, by) = self
                .run_account_join_attempt(&attempt, deadline, flow)
                .await;
            attempt.cancel();
            if self.check_join_not_aborted(ctx, flow.join_gen).is_err() {
                return;
            }
            let step = match out {
                Ok(o) if o.queued_id.is_empty() => {
                    let r = self
                        .adopt_and_finalize_joined_mesh(ctx, flow, &o.mesh_id, &o.records)
                        .await;
                    if r.is_err() && !self.join_ended() {
                        // Admitted, but not every machine took part yet: from here on as a member.
                        let deadline_ms =
                            self.now_ms() + self.joiner.opts.patience().as_millis() as i64;
                        self.run_sync_as_member_worker(ctx, flow, &by, deadline_ms)
                            .await;
                    }
                    Step::Stop
                }
                Ok(o) => {
                    let deadline_ms =
                        self.now_ms() + self.joiner.opts.patience().as_millis() as i64;
                    self.set_queued_target_for_gen(flow.join_gen, &by, &flow.tok.0.entitlement);
                    let st = self.pending_approval_status(
                        &flow.start_mesh,
                        &target,
                        &fp,
                        &o,
                        deadline_ms,
                    );
                    self.set_account_join_status_for_gen(flow.join_gen, Some(st));
                    self.run_pending_approval_worker(ctx, flow, &by, deadline_ms)
                        .await;
                    Step::Stop
                }
                Err(e) => match judge_join(&e, self.now_ms()) {
                    Verdict::AlreadyMember => {
                        let deadline_ms =
                            self.now_ms() + self.joiner.opts.patience().as_millis() as i64;
                        self.run_sync_as_member_worker(ctx, flow, &by, deadline_ms)
                            .await;
                        Step::Stop
                    }
                    Verdict::Refused {
                        code,
                        denied_until_ms,
                    } => {
                        self.set_refused(
                            flow.join_gen,
                            &flow.start_mesh,
                            &target,
                            &e.to_string(),
                            (code, denied_until_ms),
                        );
                        Step::Stop
                    }
                    // A member answered and then went away: it may have queued the request, so ask less often.
                    Verdict::Again if !by.node_id.is_empty() => {
                        lost = MAX_BACKOFF.min(lost + 1);
                        Step::Again
                    }
                    // Still offline.
                    Verdict::Again => {
                        lost = 0;
                        Step::Again
                    }
                },
            };
            if matches!(step, Step::Stop) {
                return;
            }
        }
        self.set_expired(
            flow,
            exp_ms,
            "No machine came online before sign-in expired. Bring an existing machine online and sign in again, or join via invite.",
        );
    }

    /// `runSyncAsMemberWorker`: syncs as an admitted member until one answers or the patience runs out.
    pub(crate) async fn run_sync_as_member_worker(
        &self,
        ctx: &Cancel,
        flow: &Flow,
        first: &OfferedMember,
        deadline_ms: i64,
    ) {
        while self.now_ms() < deadline_ms {
            if !self.retry_wait(ctx).await
                || self.check_join_not_aborted(ctx, flow.join_gen).is_err()
            {
                return;
            }
            if let Ok(s) = self.sync_as_member_once(ctx, first, &flow.tok).await
                && (self
                    .adopt_store_and_finalize_joined_mesh(ctx, flow, s)
                    .await
                    .is_ok()
                    || self.join_ended())
            {
                return;
            }
        }
        self.set_expired(
            flow,
            0,
            "Could not sync from an online machine in time. Sign in again to retry.",
        );
    }
}
