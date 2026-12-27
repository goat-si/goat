//! Refusals: answering requests the actor will not run, and refused writes.

use super::*;

/// After [Msg::Delete]: every request is answered "thread not found"; engine and timer messages
/// are dropped.
/// Inside a fenced message (the Pool's main bot, GOAT2_POOL=1): refused once its brain deadline
/// has passed; checked right before a thread effect, after the waits before it.
pub(super) fn brain_refusal() -> Option<Refusal> {
    goat2_host_ports::brain_deadline::call_brain_deadline_passed().then(|| {
        Refusal::new(
            Reason::BrainFenced,
            crate::core::commands::BRAIN_PERMIT_RAN_OUT,
        )
    })
}

pub(super) fn refuse_deleted(msg: Msg) {
    refuse(msg, &|| {
        Refusal::new(Reason::ThreadNotFound, "thread not found")
    });
}

impl Actor {
    /// Why a write of another machine's caller under `ceiling` is refused here: this thread's live
    /// runtime mode is above it ([Msg::Ceiling]). Nothing was done, so a repeat may run again.
    pub(super) fn ceiling_refusal(
        &self,
        ceiling: &goat2_contracts::RuntimeMode,
    ) -> Option<Refusal> {
        let card = self.host.inner.store.card(&self.id)?;
        crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode).then(|| {
            Refusal::passing(
                Reason::RuntimeModeEscalationDenied,
                format!(
                    "Thread {} runs in {} mode, above the caller's {} mode; nothing was changed.",
                    card.id,
                    card.engine.runtime_mode.as_str(),
                    ceiling.as_str()
                ),
            )
        })
    }
}

/// Answers the request in `msg` with `gone`; engine and timer messages are dropped.
pub(super) fn refuse(msg: Msg, gone: &dyn Fn() -> Refusal) {
    match msg {
        Msg::BotReceipt(_, _, inner) | Msg::Fenced(_, inner) | Msg::Ceiling(_, inner) => {
            refuse(*inner, gone)
        }
        Msg::Wake(_, reply)
        | Msg::Input(_, reply)
        | Msg::InputWithCeiling(_, _, reply)
        | Msg::ApprovedInput(_, reply)
        | Msg::UiInput(_, reply, ..)
        | Msg::TracedInput(_, reply, _) => drop(reply.send(Err(gone()))),
        Msg::ChatApproval(_, reply) => drop(reply.send(Err(gone()))),
        Msg::FreshSessionInput(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Interrupt { reply, .. } | Msg::InterruptWithCeiling { reply, .. } => {
            drop(reply.send(Err(gone())))
        }
        Msg::StopStalled { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::SwitchProvider { reply, .. } | Msg::MoveAccount(_, reply) => {
            drop(reply.send(Err(gone())))
        }
        Msg::ReconcileBotProvider { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::Stop {
            reply: Some(reply), ..
        } => drop(reply.send(Err(gone()))),
        Msg::PersistenceControl { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::GoalControl { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::CancelTask { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::ClearSession { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::RewindBranch { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::SwitchBranch { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::CancelWatchWakes(_, reply)
        | Msg::Withdraw(_, reply)
        | Msg::ResumeQueue(reply)
        | Msg::HoldQueue { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::Resolve(_, reply) => drop(reply.send(Err(gone()))),
        Msg::ResolveEscalation(_, reply) => drop(reply.send(Err(gone()))),
        Msg::ResolveWithCeiling(_, _, reply) => drop(reply.send(Err(gone()))),
        Msg::Queue(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Organize(_, reply) | Msg::OrganizeWithCeiling(_, _, reply) => {
            drop(reply.send(Err(gone())))
        }
        Msg::ChangeThread(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Detach(_, reply) => drop(reply.send(Err(gone()))),
        Msg::ArmSettleAfter { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::Delete(reply) | Msg::DeleteIdle(_, reply) | Msg::StopForPurge { reply, .. } => {
            drop(reply.send(Err(gone())))
        }
        Msg::StopForProviderLogout(reply) | Msg::StopForProviderAuthChange { reply, .. } => {
            let _ = reply.send(false);
        }
        Msg::StopForCapabilityChange(_, reply) => drop(reply.send(Err(gone()))),
        Msg::StartQueued(_, reply) => drop(reply.send(Err(gone()))),
        Msg::AutoResumeUsageLimited { reply, .. } => _ = reply.send(AutoResumeOutcome::Done),
        _ => {}
    }
}

/// What a fenced thread says (shown to the person as a command error).
pub(super) const FENCED: &str =
    "this thread could not save its log; GOAT keeps trying, so send it again in a moment";

/// The refusal a fenced thread answers every write with, before it did anything: the same command
/// runs once the thread is back.
pub(super) fn fenced_refusal() -> Refusal {
    Refusal::passing(Reason::RestartRequired, FENCED)
}

/// The refusal for a write the store refused before touching the log
/// ([crate::store::StoreError::is_refused_write]): the command fails, the thread stays writable.
pub(super) fn refused_write(err: &crate::store::StoreError) -> Refusal {
    let code = match err {
        crate::store::StoreError::PayloadTooLarge(_) => Reason::PayloadTooLarge,
        _ => Reason::InvalidRequest,
    };
    // Nothing was written: the command dedupe runs a repeat again (it gets the same answer), and
    // uploads a send marked are released (commands.rs send_with_attachments).
    Refusal::passing(code, format!("this thread's log refused the write: {err}"))
}

/// What a write does when the store refuses its line before touching the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnRefused {
    /// Fence the thread (something outside the log may already have happened).
    Fence,
    /// Fail the command only (nothing outside the log happened before the write).
    Refuse,
}

/// `invalid_params` for a send mode this build does not know (P0 2026-12-03: `mode: "queue"`).
pub fn unknown_send_mode() -> Refusal {
    Refusal::passing(
        Reason::InvalidParams,
        "mode must be one of steer, followup, collect or interrupt",
    )
}

/// `not_allowed` while the session's terminal UI holds the thread, before anything is written.
/// It passes when the terminal exits, so it is a [Refusal::passing] (P3-T).
pub(crate) const TUI_HOLDS: &str =
    "This session is open in the terminal. Close it or send from there.";
/// `not_allowed` from `open_tui` while a run or queued/background work is going, before
/// anything is done. It passes when that work ends, so it is a [Refusal::passing].
pub(crate) const TUI_WAITS_FOR_WORK: &str = "Wait for the current run and queued or background work to finish before opening the session in the terminal.";
/// `not_available` from `open_tui` after the engine session was stopped (its sign-ins declined):
/// given after something was done, so it is an unmarked [Refusal::new] and the command dedupe
/// replays it.
pub(crate) const TUI_OPEN_FAILED: &str = "Could not open the session's terminal UI.";

/// Whose run waits for a slot: a person's input goes first, a child's result next, the rest last.
pub(super) fn priority_of(source: &InputSource) -> Priority {
    match source {
        InputSource::User
        | InputSource::Slack { .. }
        | InputSource::Discord { .. }
        | InputSource::Telegram { .. }
        | InputSource::Sidecar { .. } => Priority::Human,
        InputSource::Child { .. } => Priority::Child,
        InputSource::System => Priority::Background,
    }
}

pub(super) fn input_mode_for(mode: FollowUpMode) -> InputMode {
    match mode {
        FollowUpMode::Steer => InputMode::Steer,
        FollowUpMode::Followup | FollowUpMode::Unknown(_) => InputMode::Followup,
        FollowUpMode::Collect => InputMode::Collect,
    }
}
