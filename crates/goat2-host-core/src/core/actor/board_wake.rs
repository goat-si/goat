//! Board side of threads (P0-01, P0-02, P0-06): routine child and launch results go to a
//! `board_only` parent's board; board events wake threads with [Msg::BoardWake], confirmed once logged.

use std::sync::Arc;

use goat2_contracts::{
    BoardErrorCode, BoardId, BoardWakeInput, BoardWakeResult, CreationSource, InputMode,
};
use goat2_host_ports::board::{
    BoardEffects, BoardService, BoardServiceError, BoardServiceResult, BoardStore, PostOutcome,
    StallDecision, TombstoneOutcome,
};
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
            .with_store(|st| {
                let owners = st.board_owners()?;
                let mut active = Vec::new();
                for owner in owners {
                    let bid = BoardId::for_owner(&owner);
                    if let Ok(Some(s)) = st.summary(&bid)
                        && !s.tombstoned
                        && s.high_water > 0
                    {
                        active.push((bid, s.high_water));
                    }
                }
                Ok((st.all_owed_wakes()?, st.wait_deadlines()?, active))
            })
            .await;
        match recovery {
            Ok((owed, deadlines, active)) => {
                let now = goat2_host_ports::thread_rules::now_ms().max(0) as u64;
                for (board, hw) in active {
                    host.board().note_board_post(&board, hw, now);
                }
                for (board, at) in deadlines {
                    host.board().effects().waiter_parked(&board, at);
                }
                hand_over(&host, owed).await;
                // Every board was opened to find that out: keep only those still in use open.
                if let Err(e) = host.board().close_idle_boards().await {
                    tracing::warn!(%e, "idle boards stay open");
                }
            }
            Err(e) => tracing::warn!(%e, "board wake recovery failed"),
        }
    });
    spawn(h.clone(), run_stall_monitor(h.downgrade()));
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
                // Deleted with its thread, which told whoever waited on it (board_deleted).
                Err(e) if e.code() == BoardErrorCode::NotFound => {}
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

/// Tells the threads that waited on a deleted thread's board. No board owes them this, so it is
/// tried until each took it or is gone too.
pub(crate) fn board_deleted(h: &Host, mut wakes: Vec<BoardWake>) {
    let weak = h.downgrade();
    if wakes.is_empty() {
        return;
    }
    spawn(h.clone(), async move {
        while let Some(host) = weak.upgrade() {
            wakes.retain(|wake| host.inner.store.card(&wake.thread).is_some());
            wakes = refused(&host, wakes).await;
            if wakes.is_empty() {
                break;
            }
            drop(host);
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    });
}

/// A refused hand-off stays owed on the board and is handed over again at the next start.
async fn hand_over(h: &Host, wakes: Vec<BoardWake>) {
    refused(h, wakes).await;
}

/// Hands `wakes` over and returns those their thread did not take.
async fn refused(h: &Host, wakes: Vec<BoardWake>) -> Vec<BoardWake> {
    let mut left = Vec::new();
    for wake in wakes {
        use crate::bot::runtime::BoardWakeAdmit;
        let ticket = match h.bot_runtime().board_wake_admit(h, &wake).await {
            BoardWakeAdmit::Deliver(ticket) => ticket,
            BoardWakeAdmit::Hold => {
                left.push(wake);
                continue;
            }
            BoardWakeAdmit::Drop => {
                let confirmed = h.board().with_store(move |st| st.confirm_wake(&wake)).await;
                let _ = confirmed.inspect_err(|e| tracing::warn!(%e, "board wake unconfirmed"));
                continue;
            }
        };
        let input = NewInput::system(wake.text.clone(), wake.request_id.clone());
        let make = |reply| Msg::BoardWake(input, wake.urgent, reply);
        let asked = crate::core::commands::ask(h, &wake.thread.clone(), make).await;
        if let Ok(ack) = asked {
            if let Some(ticket) = ticket {
                ticket.sent(&ack.input_id);
            }
            let confirmed = h.board().with_store(move |st| st.confirm_wake(&wake)).await;
            let _ = confirmed.inspect_err(|e| tracing::warn!(%e, "board wake unconfirmed"));
        } else {
            left.push(wake);
        }
    }
    left
}

/// Host-native 0-token stall monitor loop: wakes on board activity or poll interval, inspects only
/// active (non-dormant) boards, and emits at most one `#seq`-citing wake per stalled board.
async fn run_stall_monitor(weak: crate::core::WeakHost) {
    loop {
        let Some(host) = weak.upgrade() else { break };
        let boards = host.board().active_stall_boards();
        let notify = host.board().stall_notify().clone();
        if boards.is_empty() {
            drop(host);
            notify.notified().await;
            continue;
        }
        let now = goat2_host_ports::thread_rules::now_ms().max(0) as u64;
        for board_id in boards {
            let id = board_id.clone();
            let (_, mut snap) = match host
                .board()
                .with_store(move |st| st.stall_snapshot(&id))
                .await
            {
                Ok(found) => found,
                Err(e) => {
                    // A post that raced the thread's deletion can bring its board back here.
                    if e.code() == BoardErrorCode::NotFound {
                        host.board().note_board_tombstoned(&board_id);
                    }
                    continue;
                }
            };
            for m in &mut snap.members {
                let card = host.inner.store.card(&m.thread_key);
                m.working = m.active
                    && !m.muted
                    && card.as_ref().is_some_and(|c| c.active_run_id.is_some());
                m.held = thread_held(&host, &m.thread_key);
                m.remote = card.is_none();
            }
            match host.board().evaluate_stall(&snap, now) {
                StallDecision::EmitWake { wake, .. } => hand_over(&host, vec![*wake]).await,
                // Not watched any more: its files are free until the board is used again.
                StallDecision::Dormant { .. } | StallDecision::Capped { .. } => {
                    let closed = host.board().with_store(move |st| st.close_idle(&board_id));
                    if let Err(e) = closed.await {
                        tracing::warn!(%e, "a dormant board stays open");
                    }
                }
                StallDecision::Healthy(_) | StallDecision::Pending { .. } => {}
            }
        }
        let interval = host.board().stall_poll_interval();
        drop(host);
        tokio::select! {
            _ = notify.notified() => {},
            _ = tokio::time::sleep(interval) => {},
        }
    }
}

/// True when `thread` is held by Stop or has open requests (UsageLimit / approval / handoff).
pub(crate) fn thread_held(h: &Host, thread: &ThreadId) -> bool {
    h.is_queue_held(thread)
        || h.inner
            .store
            .fold(thread)
            .is_some_and(|f| !f.open_requests.is_empty())
}

/// Delivers an explicit operator/CLI wake doorbell (`goat2 board wake`).
pub(crate) async fn operator_wake(
    h: &Host,
    input: BoardWakeInput,
) -> BoardServiceResult<BoardWakeResult> {
    let board_id = input.board_id.clone();
    let member = input.member.clone();
    let (member_id, thread_key, high_water) = h
        .board()
        .with_store(move |st| st.resolve_wake_target(&board_id, member.as_deref()))
        .await?;
    if h.inner.store.card(&thread_key).is_none() {
        return Err(BoardServiceError::new(
            BoardErrorCode::NotFound,
            "target member thread does not exist on this host",
        ));
    }
    let token = uuid::Uuid::new_v4().simple().to_string();
    let wake = BoardWake::operator_wake(
        &input.board_id,
        &thread_key,
        &member_id,
        high_water,
        input.urgent,
        &token,
    );
    let request_id = wake.request_id.clone();
    let msg_input = NewInput {
        creation_source: Some(CreationSource::Server),
        ..NewInput::system(wake.text, wake.request_id)
    };
    let urgent = wake.urgent;
    let asked = crate::core::commands::ask(h, &thread_key, move |tx| {
        Msg::BoardWake(msg_input, urgent, tx)
    })
    .await;
    match asked {
        Ok(ack) => Ok(BoardWakeResult {
            board_id: input.board_id,
            member_id,
            thread_key,
            urgent: input.urgent,
            delivered: true,
            request_id,
            input_id: Some(ack.input_id.0),
        }),
        Err(refusal) => Err(BoardServiceError::new(
            BoardErrorCode::Busy,
            refusal.message,
        )),
    }
}

/// The host's listener for committed board changes; a tombstone tells every cancelled waiter.
struct Listener(crate::core::WeakHost);

impl BoardEffects for Listener {
    fn post_committed(&self, board_id: &BoardId, outcome: &PostOutcome) {
        if let Some(h) = self.0.upgrade() {
            let now = goat2_host_ports::thread_rules::now_ms().max(0) as u64;
            h.board()
                .note_board_post(board_id, outcome.result.event.seq, now);
            let wakes = outcome.wakes(board_id);
            spawn(h.clone(), async move { hand_over(&h, wakes).await });
        }
    }

    fn tombstoned(&self, board_id: &BoardId, _: &TombstoneOutcome) {
        if let Some(h) = self.0.upgrade() {
            h.board().note_board_tombstoned(board_id);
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
    /// Urgent deliveries (including direct owner updates) and goal wakes may steer unless a pending
    /// non-board-wake `Followup` turn sits ahead of them in the queue. Any other waits for the turn
    /// to end, so a working turn is not interrupted and queued follow-up turns preserve FIFO order.
    pub(super) async fn board_wake(
        &mut self,
        mut input: NewInput,
        urgent: bool,
    ) -> Result<InputAck, Refusal> {
        if let Some(ack) = self.prior_wake(&input.client_request_id).await? {
            return Ok(ack);
        }
        // Local and peer deliveries share the same automatic queue and restart marker.
        input.creation_source = Some(CreationSource::Server);
        let pending = self.pending();
        let joins = pending
            .iter()
            .find(|q| thread_rules::same_board_wake(q, &input.text))
            .cloned();
        if let Some(q) = joins.filter(|_| !self.bot_conversation) {
            if urgent && !self.urgent_wakes.contains(&q.input_id) {
                self.urgent_wakes.push(q.input_id.clone());
            }
            self.steer_board_wakes().await; // steers only if no pending Followup barrier sits ahead
            return Ok(InputAck {
                input_id: q.input_id,
                run_id: None,
            });
        }
        let blocked_by_followup = pending.iter().any(thread_rules::is_followup_barrier);
        let steer = (urgent || self.goal_run()) && self.wake_may_steer() && !blocked_by_followup;
        input.mode = Some(if steer {
            InputMode::Steer
        } else {
            InputMode::Followup
        });
        // As for a watch wake: a steer the engine refuses as unowned goes back to the queue.
        self.steering_watch_wake = steer;
        let accepted = self.accept_with(input, Vec::new(), true).await;
        self.steering_watch_wake = false;
        if let (true, Ok(ack)) = (urgent, &accepted)
            && !self.urgent_wakes.contains(&ack.input_id)
        {
            self.urgent_wakes.push(ack.input_id.clone());
        }
        accepted
    }

    /// A goal run: the provider reports a goal (Codex), or the running run carries a person's own
    /// `/goal` ([thread_rules::starts_goal]; never a report, child or system input).
    fn goal_run(&self) -> bool {
        let card = self.host.inner.store.card(&self.id);
        matches!(&self.phase, Phase::Running(r) if r.digest_capture.person_goal)
            || card.is_some_and(|c| goat2_host_ports::core::persistence::goal_busy(&c))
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
    /// (urgent ones; all of them in a goal run) and sit ahead of any pending `Followup` barrier go
    /// in, oldest first.
    pub(super) async fn steer_board_wakes(&mut self) {
        if !self.wake_may_steer() {
            return;
        }
        let (all, pending) = (self.goal_run(), self.pending());
        self.urgent_wakes
            .retain(|id| pending.iter().any(|q| &q.input_id == id));
        let wakes = thread_rules::steerable_wakes_before_barrier(&pending, all, &self.urgent_wakes);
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
