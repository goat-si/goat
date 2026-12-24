//! A thread stopped by a failed log write comes back on its own (#7241): its log is tried again on
//! a backoff, while every other thread keeps running.

use super::*;
use goat2_host_kit::backoff::BackoffPolicy;
use std::time::Duration;

/// 2 s doubling to a minute; a thread that then stayed well for ten minutes starts over.
pub(super) fn backoff() -> BackoffPolicy {
    BackoffPolicy::new(
        Duration::from_secs(2),
        Duration::from_secs(60),
        Duration::from_secs(600),
    )
}

impl Actor {
    /// Run after [Self::settle_fenced] for every message of a fenced thread: when the wait is over
    /// and nothing of the stopped run is still on its way here, recover the log, publish what
    /// settled it, and carry on with a fresh actor state, as after a restart.
    pub(super) fn recover_fenced(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(self.recover_fenced_inner())
    }

    async fn recover_fenced_inner(&mut self) {
        match self.fence_retry_at {
            Some(at) if Instant::now() < at => return,
            Some(_) if self.nothing_in_flight() => {}
            _ => return self.arm_fence_retry(),
        }
        let (host, id) = (self.host.clone(), self.id.clone());
        // One publish order for the recovery and its lines: a write that finds the log in use
        // again is never sent to a reader before them.
        let recovered = host.ordered(&id, || {
            let recovered = host.inner.store.recover_thread(&id)?;
            host.runtime_update(&id, |rt| rt.fenced = None);
            if let Some(settled) = &recovered.settled {
                host.publish(&id, settled);
                // The settlement can change the queue: an edit made against the old one is stale.
                if let Ok(mut queues) = host.inner.held_queues.lock() {
                    let seq = settled.card.applied_seq;
                    let _ = queues.bump_revision(&host.inner.opts.data_dir, &id, seq);
                }
            }
            crate::store::StoreResult::Ok(recovered)
        });
        let (recovered, card) = match recovered.map(|r| (r, host.inner.store.card(&id))) {
            Ok((recovered, Some(card))) => (recovered, card),
            Ok((_, None)) => return self.arm_fence_retry(),
            Err(err) => {
                tracing::warn!(thread = %id, %err, "the thread log still cannot be written");
                return self.arm_fence_retry();
            }
        };
        tracing::info!(thread = %id, "the thread log is written again: the fence is lifted");
        if let Some(epoch) = recovered.new_epoch {
            host.reset_live(&id, epoch);
        }
        host.refresh_overlay_card(&id);
        let head = card.applied_seq;
        let (mut fresh, was_held) = new_actor(host.clone(), card, self.tx.clone());
        // Late messages of the old state must not match the new one's.
        fresh.permit_generation = self.permit_generation;
        fresh.preparation_gen = self.preparation_gen;
        fresh.idle_gen = self.idle_gen;
        fresh.abandoned_checkpoint = self.abandoned_checkpoint.take();
        fresh.fence_backoff = self.fence_backoff.clone();
        fresh.fence_lifted_at = Some(Instant::now());
        *self = fresh;
        self.recover_mailbox(was_held).await;
        if let Some(after) = host.inner.opts.actor_idle_retention {
            self.arm_idle_in(after);
        }
        let _ = self.tx.send(Msg::Tick);
        let task = tokio::spawn(crate::core::settle::settle_recovered(
            host.clone(),
            id,
            head,
        ));
        host.track(&task);
    }

    /// No engine start, preparation, restore, fork or answer of the old state is still to come.
    fn nothing_in_flight(&self) -> bool {
        matches!(self.phase, Phase::Idle)
            && self.session.is_none()
            && self.pending_starts == 0
            && !self.preparing
            && !self.workspace_restoring
            && self.fork_holds.is_empty()
            && self.start_reply.is_none()
            && self.pending_goal_control.is_none()
    }

    /// A message was not admitted (a bot thread whose writes are frozen), so nothing is recovered
    /// now: wait again when no retry is still to come, so the thread never stays stopped.
    pub(super) fn keep_fence_retry(&mut self) {
        if self.is_fenced() && self.fence_retry_at.is_none_or(|at| at <= Instant::now()) {
            self.arm_fence_retry();
        }
    }

    fn arm_fence_retry(&mut self) {
        let well = self.fence_lifted_at.take().map(|at| at.elapsed());
        let wait = self.fence_backoff.next_delay(well.unwrap_or_default());
        self.fence_retry_at = Some(Instant::now() + wait);
        let tx = self.tx.downgrade();
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(tx) = tx.upgrade() {
                let _ = tx.send(Msg::Tick);
            }
        });
    }
}
