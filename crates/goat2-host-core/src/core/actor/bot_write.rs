//! The mailbox is the shared boundary for user input, wakes, queue edits and
//! scheduled permits. A pending permit has no right to start the next turn.
use super::*;
use crate::bot::runtime::BotWrite;

const ADMISSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const FINISH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

type Receipt = oneshot::Sender<Result<(), String>>;

#[derive(Default)]
pub(super) struct Writes {
    turn: Option<BotWrite>,
    receipts: Vec<Receipt>,
}

pub(super) struct Message {
    write: Option<BotWrite>,
    borrowed: bool,
    caller_waits_in_turn: bool,
    receipt: Option<Receipt>,
    pub(super) read_only: bool,
}

fn is_stranded_due(actor: &mut Actor, now: std::time::Instant) -> bool {
    let held = actor.held || !actor.session_requests.is_empty();
    actor
        .stranded
        .due(actor.host.store().fold(&actor.id), held, now)
}

impl Writes {
    pub(super) async fn enter(
        &mut self,
        actor: &mut Actor,
        msg: Msg,
        fenced_call: bool,
    ) -> Option<(Msg, Message)> {
        let (msg, receipt, outer) = match msg {
            Msg::BotReceipt(done, outer, msg) => (*msg, Some(done), outer),
            msg => (msg, None, None),
        };
        if let Msg::TracedInput(_, _, trace) | Msg::UiInput(_, _, _, Some(trace)) = &msg {
            trace.mark("mailbox_dequeue");
        }
        let mut entry = Message {
            write: None,
            borrowed: outer.is_some(),
            caller_waits_in_turn: fenced_call
                || matches!(&msg,
                Msg::Input(input, _) | Msg::TracedInput(input, ..)
                | Msg::InputWithCeiling(input, ..) | Msg::Wake(input, _)
                if input.caller_run.as_ref().is_some_and(|c| c.thread_id == actor.id)),
            receipt,
            read_only: false,
        };
        let permit = matches!(
            &msg,
            Msg::Permit(_) | Msg::PlanPermit { .. } | Msg::DiskPermit { .. }
        );
        // #6113: an immediate permit uses the write that admitted its input.
        let immediate = permit && actor.start_admitted;
        let outer = outer.or_else(|| self.turn.as_ref().filter(|_| immediate).cloned());
        if !actor.bot_conversation || actor.deleted {
            return Some((msg, entry));
        }
        if let Msg::IdleCheck(gen_) = &msg {
            let needs_write = matches!(actor.phase, Phase::Idle)
                && (actor.deferred_bot_switch.is_some()
                    || (*gen_ == actor.idle_gen
                        && is_stranded_due(actor, std::time::Instant::now())));
            if !needs_write {
                entry.read_only = true;
                return Some((msg, entry));
            }
        }
        // Only the original turn's own completion and shutdown messages may
        // use its guard after admission closes. Followups always re-enter.
        if self.turn.is_some()
            && matches!(
                msg,
                Msg::Engine { .. }
                    | Msg::Started { .. }
                    | Msg::DiskStartSlot { .. }
                    | Msg::OverflowDuringStart { .. }
                    | Msg::Stop { .. }
                    | Msg::StopCascade { .. }
                    | Msg::ForceStop(..)
                    | Msg::Interrupt { .. }
                    | Msg::InterruptWithCeiling { .. }
                    | Msg::StopForProviderLogout(..)
                    | Msg::StopForProviderAuthChange { .. }
                    | Msg::MemoryWithdrawalFailed { .. }
                    | Msg::ForceWithdrawMemory { .. }
            )
        {
            return Some((msg, entry));
        }
        let host = &actor.host;
        let check_owner = host.hub_managed()
            && (matches!(
                msg,
                Msg::Input(..)
                    | Msg::FreshSessionInput(..)
                    | Msg::UiInput(..)
                    | Msg::TracedInput(..)
                    | Msg::InputWithCeiling(..)
                    | Msg::ApprovedInput(..)
                    | Msg::Wake(..)
            ) || permit
                || (outer.is_none() && msg_part(&msg) == 1));
        let asked = tokio::time::Instant::now();
        let admission = tokio::time::timeout(ADMISSION_TIMEOUT, async {
            let permit = || host.bot_runtime().output_permit(host, &actor.id);
            let fence = if check_owner {
                crate::bot::output_allowed(host, &actor.id).await?;
                permit().map_err(|e| e.to_string())?.map(|p| p.fence)
            } else {
                None
            };
            let write = match outer {
                Some(write) if !host.bot_runtime().bot_writes_frozen(host) => write,
                Some(_) => return Err("Hub writes are frozen".to_owned()),
                None => host.bot_runtime().begin_bot_write(host).await?,
            };
            // A seal can outlive a short permit. Never renew a caller's deadline or revoked fence.
            if check_owner {
                if !fenced_call
                    && matches!(permit(), Err(crate::bot::pool_brain::BrainRefusal::Expired))
                {
                    crate::bot::output_allowed(host, &actor.id).await?;
                }
                if permit().map_err(|e| e.to_string())?.map(|p| p.fence) != fence {
                    return Err("Hub owner fence changed during admission".into());
                }
                crate::bot::output_still_valid(host, &actor.id)?;
            }
            Ok(write)
        })
        .await
        .unwrap_or_else(|_| Err("Hub write admission timed out".to_owned()));
        match admission {
            Ok(write) => {
                entry.write = Some(write);
                Some((msg, entry))
            }
            Err(why) => {
                if permit && matches!(actor.phase, Phase::WaitingPermit) {
                    // The caller skips leave() on refusal. Cancel the pending
                    // start and fail its receipts before releasing admission.
                    actor.withdraw_starts();
                    actor.phase = Phase::Idle;
                    actor.arm_idle();
                    if actor.pending_starts == 0 {
                        for done in self.receipts.drain(..) {
                            let _ = done.send(Err(why.clone()));
                        }
                        self.turn.take();
                    }
                    actor.start_only = None;
                    actor.start_admitted = false;
                    actor.fail_pending_goal_control(Reason::BrainFenced, why.clone());
                    if let Some(reply) = actor.start_reply.take() {
                        let _ = reply.send(Err(Refusal::passing(Reason::BrainFenced, why.clone())));
                    }
                }
                if matches!(msg, Msg::IdleCheck(g) if g == actor.idle_gen)
                    && matches!(actor.phase, Phase::Idle)
                {
                    let now = std::time::Instant::now();
                    if is_stranded_due(actor, now) {
                        actor.stranded.attempted(actor.id.as_str(), now);
                    }
                    if let Some(delay) = actor.stranded.retry_in(now) {
                        actor.arm_idle_in(delay);
                    }
                }
                let why = if matches!(msg, Msg::UiInput(..)) {
                    let waited_ms = asked.elapsed().as_millis() as u64;
                    tracing::warn!(thread = %actor.id, %why, waited_ms, "Hub refused a person's message to a bot");
                    actor.host.hub_now().refusal(&why).into()
                } else {
                    why
                };
                refuse(msg, &|| Refusal::passing(Reason::BrainFenced, why.clone()));
                None
            }
        }
    }

    pub(super) async fn leave(&mut self, actor: &Actor, mut message: Message) {
        // An immediate scheduler permit is already admitted but arrives in the
        // next mailbox message. Keep its guard and receipt across that gap.
        let active = matches!(actor.phase, Phase::Starting(_) | Phase::Running(_))
            || (matches!(actor.phase, Phase::WaitingPermit) && actor.start_admitted)
            || actor.pending_starts != 0;
        if self.turn.is_none() && active {
            self.turn = message.write.take();
        }
        if self.turn.is_some() && !active {
            message.write = self.turn.take();
            message.borrowed = false;
        }
        if let Some(turn) = &self.turn {
            // Non-UI callers wait off the mailbox for the retained turn to finish.
            drop(message.write);
            if let Some(done) = message.receipt {
                if !turn.protected() || message.borrowed {
                    let _ = done.send(Ok(()));
                } else if message.caller_waits_in_turn {
                    // The engine cannot finish until this tool call returns.
                    // Keep the mutation dirty and refuse a premature success.
                    let _ = done.send(Err("Hub replication awaits the calling turn".into()));
                } else {
                    self.receipts.push(done);
                }
            }
            return;
        }
        let result = match message.write {
            Some(write) if !message.borrowed => {
                // Losing the receipt cannot undo an effect. Leave its dirty
                // revision to the coordinator and let the mailbox advance.
                tokio::time::timeout(FINISH_TIMEOUT, write.finish(&actor.host))
                    .await
                    .unwrap_or_else(|_| {
                        Err(
                            "Hub replication timed out. Please read the thread before resending."
                                .into(),
                        )
                    })
            }
            other => {
                drop(other);
                Ok(())
            }
        };
        if let Err(error) = &result {
            tracing::warn!(%error, "Bot revision awaits Hub replication");
        }
        for sender in self.receipts.drain(..).chain(message.receipt) {
            let _ = sender.send(result.clone());
        }
    }
}

#[cfg(test)]
#[path = "bot_write/tests.rs"]
mod tests;
