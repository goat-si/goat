//! Board side of threads (P0-01, P0-02, P0-06): routine child and launch results go to a
//! `board_only` parent's board; board events wake threads with [Msg::BoardWake], confirmed once logged.

use std::sync::Arc;

use goat2_contracts::{BoardId, CreationSource, InputMode};
use goat2_host_ports::board::{BoardEffects, BoardService, PostOutcome, TombstoneOutcome};
use goat2_host_ports::thread_rules::{self, BoardWake, ChildResult};

use super::*;

/// Posts a routine result to its owner's board when the board routes it (checking the journal too
/// when `recovering`). True once it is durably there: the owner is not woken; false: wake as before.
pub(crate) async fn route(h: &Host, result: ChildResult, recovering: bool) -> bool {
    let owner = result.owner.clone();
    let found = h
        .board()
        .with_store(move |st| st.child_result_route(&result, recovering));
    let posted = match found.await {
        Ok(Some((_, None))) => return true,
        Ok(Some((caller, Some(input)))) => h.board().service().post(&caller, input).await.map(drop),
        Ok(None) => return false,
        Err(e) => Err(e),
    };
    posted
        .inspect_err(|e| tracing::warn!(%owner, %e, "board post failed; waking"))
        .is_ok()
}

pub(crate) async fn route_child(h: &Host, owner: &ThreadId, o: &ChildOutcome, rec: bool) -> bool {
    let run = o.child_run_id.as_ref().map(|r| r.as_str());
    let result = ChildResult::new(owner, &o.child_thread_id, &o.status, &o.summary, run);
    route(h, result, rec).await
}

/// Registers the wake listener and hands over every wake the boards still owe (as recovery ends).
pub(crate) fn start(h: &Host) {
    (h.board().effects()).register_wake_listener(Arc::new(Listener(h.downgrade())));
    let (host, weak, effects) = (h.clone(), h.downgrade(), h.board().effects().clone());
    spawn(h.clone(), async move {
        let recovery = host
            .board()
            .with_store(|st| Ok((st.all_owed_wakes()?, st.wait_deadlines()?)))
            .await;
        match recovery {
            Ok((owed, deadlines)) => {
                for (board, at) in deadlines {
                    host.board().effects().waiter_parked(&board, at);
                }
                hand_over(&host, owed).await;
            }
            Err(e) => tracing::warn!(%e, "board wake recovery failed"),
        }
    });
    spawn(h.clone(), async move {
        loop {
            let (board, recover) = effects.next_due_board().await;
            let Some(host) = weak.upgrade() else { break };
            let retry = || {
                let now = goat2_host_ports::thread_rules::now_ms().max(0) as u64;
                effects.schedule_check(&board, now + 1_000, recover);
            };
            let Ok(write) = crate::api::WsHost::begin_board_write(&host, &board).await else {
                retry();
                continue;
            };
            let due = host
                .board()
                .due_wakes(board.clone(), host.store().clone(), recover)
                .await;
            drop(write);
            match due {
                Ok(wakes) if !wakes.is_empty() => {
                    spawn(host.clone(), async move { hand_over(&host, wakes).await });
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(%e, "board deadline check failed");
                    retry();
                }
            }
        }
    });
}

fn spawn(h: Host, work: impl std::future::Future<Output = ()> + Send + 'static) {
    h.track(&tokio::spawn(work));
}

/// A refused hand-off stays owed on the board and is handed over again at the next start.
async fn hand_over(h: &Host, wakes: Vec<BoardWake>) {
    for wake in wakes {
        use crate::bot::runtime::BoardWakeAdmit;
        let ticket = match h.bot_runtime().board_wake_admit(h, &wake).await {
            BoardWakeAdmit::Deliver(ticket) => ticket,
            BoardWakeAdmit::Hold => continue,
            BoardWakeAdmit::Drop => {
                let confirmed = h.board().with_store(move |st| st.confirm_wake(&wake)).await;
                let _ = confirmed.inspect_err(|e| tracing::warn!(%e, "board wake unconfirmed"));
                continue;
            }
        };
        let input = NewInput {
            creation_source: Some(CreationSource::Server),
            ..NewInput::system(wake.text.clone(), wake.request_id.clone())
        };
        let make = |reply| Msg::BoardWake(input, wake.urgent, reply);
        let asked = crate::core::commands::ask(h, &wake.thread.clone(), make).await;
        if let Ok(ack) = asked {
            if let Some(ticket) = ticket {
                ticket.sent(&ack.input_id);
            }
            let confirmed = h.board().with_store(move |st| st.confirm_wake(&wake)).await;
            let _ = confirmed.inspect_err(|e| tracing::warn!(%e, "board wake unconfirmed"));
        }
    }
}

/// The host's listener for committed board changes; a tombstone tells every cancelled waiter.
struct Listener(crate::core::WeakHost);

impl BoardEffects for Listener {
    fn post_committed(&self, board_id: &BoardId, outcome: &PostOutcome) {
        if let Some(h) = self.0.upgrade() {
            let wakes = outcome.wakes(board_id);
            spawn(h.clone(), async move { hand_over(&h, wakes).await });
        }
    }

    fn tombstoned(&self, board_id: &BoardId, _: &TombstoneOutcome) {
        if let Some(h) = self.0.upgrade() {
            let (board, host) = (board_id.clone(), h.clone());
            spawn(h, async move {
                let owed = host.board().with_store(move |st| st.owed_wakes(&board));
                hand_over(&host, owed.await.unwrap_or_default()).await
            });
        }
    }
}

impl Actor {
    /// [Msg::BoardWake]: automatic, admitted once per request id, never releasing a Stop or usage-limit
    /// hold. A board with a wake still queued keeps that one row (made urgent by an urgent wake).
    /// Only an urgent wake, or any wake during a goal run, steers into a running turn; any other
    /// waits for the turn to end, so a working turn is not interrupted.
    pub(super) async fn board_wake(
        &mut self,
        mut input: NewInput,
        urgent: bool,
    ) -> Result<InputAck, Refusal> {
        if let Some(ack) = self.prior_wake(&input.client_request_id).await? {
            return Ok(ack);
        }
        let mut queued = self.pending().into_iter();
        let joins = queued.find(|q| thread_rules::same_board_wake(q, &input.text));
        if let Some(q) = joins.filter(|_| !self.bot_conversation) {
            if urgent {
                self.urgent_wakes.push(q.input_id.clone());
            }
            self.steer_board_wakes().await; // the row goes in now if it may and nothing holds it
            return Ok(InputAck {
                input_id: q.input_id,
                run_id: None,
            });
        }
        let steer = (urgent || self.goal_run()) && self.wake_may_steer();
        input.mode = Some(if steer {
            InputMode::Steer
        } else {
            InputMode::Followup
        });
        // As for a watch wake: a steer the engine refuses as unowned goes back to the queue.
        self.steering_watch_wake = steer;
        let accepted = self.accept_with(input, Vec::new(), true).await;
        self.steering_watch_wake = false;
        if let (true, Ok(ack)) = (urgent, &accepted) {
            self.urgent_wakes.push(ack.input_id.clone());
        }
        accepted
    }

    /// A goal run: the provider reports a goal (Codex), or a person started the run with `/goal`
    /// (any engine). Its turns can last for hours, so board wakes go in at its item boundaries.
    fn goal_run(&self) -> bool {
        use goat2_engine_api::CodexGoalCommand::{Resume, Set};
        let card = self.host.inner.store.card(&self.id);
        let goal = |t: &String| {
            matches!(
                goat2_engine_api::codex_goal_command(t),
                Some(Set(_) | Resume)
            )
        };
        card.is_some_and(|c| goat2_host_ports::core::persistence::goal_busy(&c))
            || matches!(&self.phase, Phase::Running(r) if r.digest_capture.user_messages.iter().any(goal))
    }

    /// A board wake steers only into a started turn that steers ([Self::wake_steers_now]: not a
    /// bot, not stopping), with no Stop hold, usage limit or open request.
    fn wake_may_steer(&self) -> bool {
        !self.held
            && !self.has_open_usage_limit()
            && self.wake_steers_now()
            && (self.host.inner.store.fold(&self.id)).is_some_and(|f| f.open_requests.is_empty())
    }

    /// At each finished item or usage report of the running turn: queued board wakes that may steer
    /// (urgent ones; all of them in a goal run) and are no longer held go in, oldest first.
    pub(super) async fn steer_board_wakes(&mut self) {
        if !self.wake_may_steer() {
            return;
        }
        let (all, mut wakes) = (self.goal_run(), self.pending());
        self.urgent_wakes
            .retain(|id| wakes.iter().any(|q| &q.input_id == id));
        let urgent = &self.urgent_wakes;
        wakes.retain(|q| thread_rules::is_board_wake(q) && (all || urgent.contains(&q.input_id)));
        for wake in &wakes {
            self.steering_watch_wake = true;
            let steered = self.wake_may_steer()
                && (self.steer_now(wake, false).await).is_ok_and(|r| r.is_some());
            self.steering_watch_wake = false;
            if !steered {
                break;
            }
        }
    }

    /// The ack of an input already accepted under `request`: concurrent sweeps can find the same
    /// owed wake, and the actor serializes this check with admission, so it is written once.
    pub(super) async fn prior_wake(&self, request: &str) -> Result<Option<InputAck>, Refusal> {
        let store = self.host.store().clone();
        let (thread, request) = (self.id.clone(), request.to_owned());
        let found = tokio::task::spawn_blocking(move || -> crate::store::StoreResult<_> {
            let lines = store.read_after(&thread, 0)?;
            Ok(lines.into_iter().find_map(|line| match line.event {
                LogEvent::InputAccepted(i) if i.client_request_id == request => Some(i.input_id),
                _ => None,
            }))
        });
        match found.await {
            Ok(Ok(id)) => Ok(id.map(|input_id| InputAck {
                input_id,
                run_id: None,
            })),
            _ => Err(Refusal::new(Reason::Internal, "failed to read wakes")),
        }
    }
}
