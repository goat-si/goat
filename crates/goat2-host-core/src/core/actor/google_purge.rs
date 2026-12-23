//! Actor methods for Google Workspace connector data
//! (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md).

use super::*;

impl Host {
    /// The thread's log was rewritten under a new epoch: its subscribers drop what they hold and
    /// read it again.
    pub(crate) fn reset_live(&self, id: &ThreadId, epoch: goat2_contracts::Epoch) {
        self.stream_clear(id);
        if let Some(entry) = self.inner.live.lock().expect("live").get_mut(id) {
            let _ = entry.tx.send(crate::api::ThreadLive::Reset {
                epoch,
                reason: goat2_contracts::ResetReason::EpochChanged,
            });
        }
    }
}

impl Actor {
    /// Take what a Google Workspace connector returned out of a row before it is stored or sent to
    /// a client. In a run that called one, that includes rows whose server the engine did not name.
    pub(super) fn strip_google_data(&self, run_id: &RunId, item: &mut TurnItem) {
        if goat2_contracts::strip_google_tool_data(item) {
            return;
        }
        let Some(connectors) = self.host.inner.mcp.connectors() else {
            return;
        };
        // Claude reads a long result back from the file it saved it in, also in a later run.
        if goat2_contracts::strip_saved_result_data(
            item,
            &connectors.google_access.called_by(&self.id),
        ) {
            return;
        }
        let session = self.session.as_ref();
        // These engines always name the server of an MCP call.
        if session.is_some_and(|s| {
            matches!(
                s.engine_ref.driver,
                goat2_contracts::EngineDriver::Codex | goat2_contracts::EngineDriver::ClaudeAgent
            )
        }) {
            return;
        }
        let called = connectors
            .google_access
            .called_in(&self.id, run_id, session.map(|s| s.pgen));
        goat2_contracts::strip_unnamed_tool_data(item, &called);
    }

    /// Why `msg` is refused while a confirmed disconnect clears this thread. A person's messages wait
    /// in the queue. What agents send, and everything that would start, copy or move the engine
    /// session, is refused.
    pub(super) fn purge_refusal(&self, msg: &Msg) -> Option<Refusal> {
        let refused = match msg {
            Msg::BotReceipt(_, _, inner) | Msg::Fenced(_, inner) | Msg::Ceiling(_, inner) => {
                return self.purge_refusal(inner);
            }
            Msg::Input(input, _)
            | Msg::InputWithCeiling(input, ..)
            | Msg::TracedInput(input, ..)
            | Msg::UiInput(input, ..) => !typed_by_person(input),
            Msg::FreshSessionInput(..)
            | Msg::ApprovedInput(..)
            | Msg::Wake(..)
            | Msg::BoardWake(..)
            | Msg::OpenTui(..)
            | Msg::SwitchProvider { .. }
            | Msg::ReconcileBotProvider { .. }
            | Msg::PersistenceControl { .. }
            | Msg::GoalControl { .. }
            | Msg::StartQueued(..)
            | Msg::Promote(..)
            | Msg::Delete(..)
            | Msg::DeleteIdle(..)
            | Msg::AcquireForkHead { .. }
            | Msg::ClearSession { .. }
            | Msg::RewindBranch { .. }
            | Msg::SwitchBranch { .. } => true,
            _ => false,
        };
        (refused && self.host.purge_fences(&self.id)).then(|| {
            Refusal::passing(
                Reason::NotAllowed,
                "This conversation is being cleared after a disconnect. Try again in a moment.",
            )
        })
    }

    /// A child that is being cleared reports without its words, which can repeat the removed data.
    pub(super) fn strip_purged_child(&self, outcome: &mut ChildOutcome) {
        if self.host.purge_fences(&outcome.child_thread_id) {
            outcome.summary = goat2_contracts::CONNECTOR_DISCONNECT_TOMBSTONE_TEXT.to_owned();
        }
    }

    /// [Msg::StopForPurge]. The queue and the person's hold on it stay as they are.
    pub(super) async fn stop_for_purge(&mut self, clear: bool) -> Result<(), Refusal> {
        const WHY: &str = "connector disconnected";
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        // Its terminal app holds the engine session: ending it is the person's choice.
        self.check_tui_free().await?;
        if let Phase::Running(run) = &mut self.phase {
            run.interrupted_by.get_or_insert_with(|| {
                Box::new(InterruptedBy {
                    reason: Some(WHY.to_owned()),
                    stopped_by: None,
                })
            });
        }
        self.stop_for_reset(WHY, true).await?;
        if !self.fork_holds.is_empty() {
            return Err(Refusal::passing(
                Reason::ThreadRunning,
                "This conversation is being forked.",
            ));
        }
        if clear {
            self.write_durable(vec![LogEvent::SessionCleared(
                goat2_contracts::SessionCleared {
                    reason: goat2_contracts::SessionClearReason::UserClear,
                    cleared_by: Some(goat2_contracts::Actor::System),
                },
            )])?;
        }
        Ok(())
    }
}

fn typed_by_person(input: &NewInput) -> bool {
    input.from.is_human()
        && input.sender_thread_id.is_none()
        && !matches!(
            input.created_by,
            Some(goat2_contracts::Actor::Agent | goat2_contracts::Actor::System)
        )
        && !matches!(input.creation_source, Some(CreationSource::Mcp))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::test_hosts::make_host_with;
    use crate::engine::fake::FakeScript;

    #[tokio::test]
    async fn an_unnamed_row_loses_its_output_only_in_a_run_that_called_google() {
        let (host, _dir, _) = make_host_with(|_| {}, FakeScript::default()).await;
        let thread = ThreadId::new("t");
        host.store()
            .create(&thread, crate::test_store::created())
            .unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let card = host.store().card(&thread).unwrap();
        let (actor, _) = super::super::spawn::new_actor(host.clone(), card, tx);
        let row = || -> TurnItem {
            serde_json::from_value(
                serde_json::json!({"id": "tool", "threadId": "t", "ordinal": 1,
                "status": "completed", "updatedAt": "2026-12-23T00:00:00Z", "type": "dynamic_tool",
                "toolName": "Search messages", "input": {}, "output": "CANARY"}),
            )
            .unwrap()
        };
        let (google, other) = (RunId::new("r1"), RunId::new("r2"));
        host.inner
            .mcp
            .connectors()
            .unwrap()
            .google_access
            .record(
                "gmail",
                &thread,
                goat2_host_ports::connectors::google_ledger::AccessPoint {
                    run_id: Some(google.clone()),
                    ..Default::default()
                },
                "2026-12-23T10:00:00Z",
            )
            .unwrap();
        let text = |run: &RunId| {
            let mut item = row();
            actor.strip_google_data(run, &mut item);
            serde_json::to_string(&item).unwrap()
        };
        assert!(!text(&google).contains("CANARY"));
        assert!(text(&other).contains("CANARY"));
        drop(actor);
        host.shutdown().await;
    }
}
