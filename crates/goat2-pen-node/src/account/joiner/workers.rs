//! The account join's background workers (`account_join.go:957-1155`): waiting for a locked mesh's approval, for a
//! member to come online, and for a sync as a member that was already admitted. Each retries every `AccountJoinRetry`
//! until its deadline, stops at once when its generation is replaced, the daemon stops, a sign-out or a deletion
//! begins, and reports a blocker or the expiry in the status.
//!
//! Owner: lane P2-G (account), part `joiner`.

use goat2_pen_net::clock::Cancel;
use tokio::time::Instant;

use super::join_flow::Flow;
use super::race::JoinFail;
use super::seams::OfferedMember;
use super::status::AccountMeshJoinStatus;
use crate::account::Account;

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
        tokio::select! {
            () = ctx.cancelled() => false,
            () = tokio::time::sleep(self.joiner.opts.retry()) => true,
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

    fn conflict_now(&self) -> bool {
        self.account_join_status()
            .is_some_and(|s| s.state == "conflict_non_solo")
    }

    fn set_expired(&self, flow: &Flow, expires_at: i64, reason: &str) {
        self.set_account_join_status_for_gen(
            flow.join_gen,
            Some(AccountMeshJoinStatus {
                expires_at,
                reason: reason.into(),
                can_retry: true,
                requires_sign_in: true,
                ..AccountMeshJoinStatus::new(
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
                    // Another outgoing join may have run meanwhile: retry until the deadline unless it was a blocker.
                    if self.conflict_now() {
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
        while self.now_ms() < exp_ms {
            if !self.retry_wait(ctx).await || self.retry_blocked(ctx, flow) {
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
                    if r.is_ok() || self.conflict_now() {
                        Step::Stop
                    } else {
                        Step::Again
                    }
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
                Err(JoinFail::Refused { reason, .. }) if reason == "already a member" => {
                    let deadline_ms =
                        self.now_ms() + self.joiner.opts.patience().as_millis() as i64;
                    self.run_sync_as_member_worker(ctx, flow, &by, deadline_ms)
                        .await;
                    Step::Stop
                }
                // Still offline: wait and retry.
                Err(JoinFail::NoMemberOnline | JoinFail::DeadlineExceeded) => Step::Again,
                Err(e) => {
                    self.set_account_join_status_for_gen(
                        flow.join_gen,
                        Some(AccountMeshJoinStatus {
                            reason: super::status::sanitize_account_join_error(&e.to_string()),
                            can_retry: true,
                            ..AccountMeshJoinStatus::new("refused", &flow.start_mesh, &target, &fp)
                        }),
                    );
                    Step::Stop
                }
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
            if let Ok(s) = self.sync_as_member_once(ctx, first, &flow.tok).await {
                if self
                    .adopt_store_and_finalize_joined_mesh(ctx, flow, s)
                    .await
                    .is_ok()
                {
                    return;
                }
                if self.conflict_now() {
                    return;
                }
            }
        }
        self.set_expired(
            flow,
            0,
            "Could not sync from an online machine in time. Sign in again to retry.",
        );
    }
}
