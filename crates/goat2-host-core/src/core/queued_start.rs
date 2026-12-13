//! [Host::start_queued_input]; held-queue & monotonic revision persistence live in
//! `goat2_host_ports::core::queue_revision`.

use super::*;

/// [Host::start_queued_input]'s answer: the start was accepted (acceptance is not execution).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedStart {
    /// The run carrying the input, once its run.started is written. None: the run waits for a
    /// run or process-start slot and starts by itself when one frees (or the start did not
    /// happen after all: a Stop, the fence, shutdown); the queue shows where the input is.
    pub run_id: Option<RunId>,
}

impl Host {
    /// Start one queued input of a stopped thread now, alone (`queued_run.start`, a later UI
    /// command). Decided by the thread's actor in one message; the Stop hold stays, so the other
    /// queued inputs wait after this run. Refusals, all before any effect: `restart_required`
    /// (fenced), `thread_running` (no Stop hold, or a run active or starting), `not_queued`
    /// (stale selection), `resend_held`, and the terminal UI's refusal. Authority is the
    /// caller's surface's (MCP: the caller's own child).
    pub async fn start_queued_input(
        &self,
        thread_id: &ThreadId,
        input_id: &goat2_contracts::InputId,
    ) -> Result<QueuedStart, actor::Refusal> {
        self.probe_queued_start_plan(thread_id).await;
        self.start_queued_input_after_probe(thread_id, input_id)
            .await
    }

    /// Probe without holding the command lock, caller's run fence, or the target actor.
    /// Admission always checks the current card and provider state again in the actor.
    pub async fn probe_queued_start_plan(&self, thread_id: &ThreadId) {
        if let Some(card) = self.inner.store.card(thread_id)
            && actor::effective_card_plan(self, &card)
        {
            let _ = self
                .inner
                .providers
                .instance_plan_mode(
                    self,
                    &card.engine.provider_instance_id,
                    self.inner.opts.plan_mode_enabled,
                )
                .await;
        }
    }

    pub async fn start_queued_input_after_probe(
        &self,
        thread_id: &ThreadId,
        input_id: &goat2_contracts::InputId,
    ) -> Result<QueuedStart, actor::Refusal> {
        let run_id =
            commands::ask(self, thread_id, |tx| Msg::StartQueued(input_id.clone(), tx)).await?;
        Ok(QueuedStart { run_id })
    }
}
