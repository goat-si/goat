//! Host `thread_actions` module (lane P5-T).
//! Pure rules, promotion validation, and delete-receipt persistence live in `goat2_host_ports::thread_actions`.

/// Settlement and snooze rules over card fields (pure logic, in goat2-host-ports).
pub use goat2_host_ports::thread_rules as rules;
mod delete;
mod restore;
mod set_project;
#[cfg(test)]
mod set_project_tests;
pub(crate) mod timers;
pub mod title;
pub use goat2_host_kit::title_prompt;

#[cfg(test)]
mod tests;

use std::path::Path;

use goat2_contracts::{LogEvent, ThreadCard, ThreadEnvMode, ThreadId, ThreadStatus};

use crate::api::Reason;
use crate::core::Host;
use crate::core::actor::{Msg, Refusal};
pub use goat2_host_ports::thread_actions::*;

fn thread_not_found() -> Refusal {
    Refusal::new(Reason::ThreadNotFound, "thread not found")
}

fn internal_refusal(msg: impl Into<String>) -> Refusal {
    Refusal::new(Reason::Internal, msg)
}

/// Thread organization, detachment, worktree promotion, and auto-settle sweeps on [`Host`].
impl Host {
    /// Run a thread action in the thread's actor and return the card after it.
    pub async fn organize(&self, id: &ThreadId, op: OrganizeOp) -> Result<ThreadCard, Refusal> {
        let is_settle = matches!(op, OrganizeOp::Settle { .. });
        let card = crate::core::commands::ask(self, id, |tx| Msg::Organize(op, tx)).await?;
        if is_settle {
            let devices = self.devices().clone();
            let tid = id.clone();
            let device_cleanup = tokio::spawn(async move {
                devices.release_thread(tid.as_str()).await;
            });
            self.track(&device_cleanup);
        }
        Ok(card)
    }

    pub(crate) fn is_thread_running(&self, id: &ThreadId) -> bool {
        self.runtime_of(id).and_then(|rt| rt.active_run).is_some()
            || self
                .inner
                .store
                .card(id)
                .is_some_and(|card| card.status == ThreadStatus::Running)
    }

    fn has_active_local_thread_for_root(
        &self,
        workspace_root: &Path,
        exclude_id: &ThreadId,
    ) -> bool {
        let target_real =
            std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
        for card in self.inner.store.cards() {
            if card.id == *exclude_id || card.archived_at.is_some() {
                continue;
            }
            let Some(ws) = &card.workspace else {
                continue;
            };
            if ws.mode != ThreadEnvMode::Local {
                continue;
            }
            let card_root = Path::new(&ws.root);
            let card_real =
                std::fs::canonicalize(card_root).unwrap_or_else(|_| card_root.to_path_buf());
            if card_real != target_real {
                continue;
            }
            if card.status == ThreadStatus::Running
                || self
                    .runtime_of(&card.id)
                    .and_then(|rt| rt.active_run)
                    .is_some()
            {
                return true;
            }
        }
        false
    }

    /// Cuts a thread off its parent or launcher for good (#7242): the link on its card, the launch
    /// binding and the completion wakes. Nothing is owed to the old owner after this answers, so
    /// it can be deleted. Refused where the link carries limits ([detach::decide]).
    ///
    /// Lock order as `thread.unwatch`: the owner's wake admission lock (no wake is on its way to
    /// its mailbox), then its caller fence (no call of its run is acting on this thread as its
    /// own). The caller holds no thread's fence.
    pub async fn detach_thread(
        &self,
        id: &ThreadId,
        ceiling: Option<goat2_contracts::RuntimeMode>,
    ) -> Result<ThreadCard, Refusal> {
        let card = self.inner.store.card(id).ok_or_else(thread_not_found)?;
        // Refused before any lock: without a link there is no owner to order against.
        detach::decide(&card, false, ceiling.as_ref())?;
        let owner = detach::link_owner(&card).ok_or_else(thread_not_found)?;
        let fence = self.fence_lock(&owner);
        let card = {
            let admission = self.inner.mesh.remote_dispatch().wake_admission(&owner);
            let _admitted = admission.lock().await;
            // The fence only orders the send. Held for the answer, it could wait on this thread's
            // actor while that waits on a call that needs the owner's actor.
            let fenced = fence.lock().await;
            let sent =
                crate::core::commands::ask_send(self, id, |tx| Msg::Detach(ceiling, tx), |_| {})?;
            drop(fenced);
            sent.await?
        };
        // A round the old parent still counts as running ends there, also one a call of its run
        // registered meanwhile (it held the fence). Recorded only: it wakes nobody.
        let _fenced = fence.lock().await;
        let counted = |f: goat2_contracts::Fold| f.running_child_ids.contains(id);
        if self.inner.store.fold(&owner).is_some_and(counted) {
            let ended = LogEvent::ChildReported(detach::ended_round(&card));
            self.append(&owner, vec![ended])
                .map_err(|e| internal_refusal(e.to_string()))?;
        }
        Ok(card)
    }

    /// Promotes a thread's worktree branch into a target branch without switching the project
    /// root's checked-out branch.
    pub async fn promote_worktree_branch(
        &self,
        id: &ThreadId,
        req: PromoteRequest,
    ) -> Result<PromoteOutcome, Refusal> {
        let card = self.inner.store.card(id).ok_or_else(thread_not_found)?;
        Box::pin(promote::promote_worktree_branch(
            &self.inner.opts.data_dir,
            &card,
            req,
            || self.is_thread_running(id),
            |root| self.has_active_local_thread_for_root(root, id),
        ))
        .await
    }

    /// One auto-settle pass over the card index with the host's quiet time (what the timer
    /// runs); returns how many threads it settled.
    pub async fn sweep_auto_settle(&self) -> usize {
        timers::sweep(self, self.inner.opts.auto_settle_after).await
    }

    /// One auto-settle pass with an explicit quiet time (tests and tools; the background sweep
    /// uses `HostOptions::auto_settle_after`).
    pub async fn sweep_auto_settle_after(&self, after: std::time::Duration) -> usize {
        timers::sweep(self, Some(after)).await
    }
}
