//! Thread boards over the UI and phone WebSocket (capability [goat2_contracts::BOARD_WS_CAPABILITY]).
//!
//! The caller is always the person (a desktop window, the hosted web or a paired phone whose scopes
//! [super::phone_policy] already checked), so every call runs as [BoardCaller::Person]; the one thread
//! principal here is the thread the person explicitly enrols with `join_thread`.
//!
//! Live view: one [BoardHub] per router listens on the host's [goat2_host_ports::board::BoardEffectHub]
//! and nudges the boards a connection watches. A watching task never trusts the nudge's content: it
//! re-reads the board after the last `seq` it sent, so a nudge that arrives late, twice or never
//! loses nothing and sends nothing twice. The hub announces posts and tombstones only; joins and plan
//! edits made here nudge directly, and a slow tick compares each watched board's summary to catch the
//! changes other callers (agents through MCP) commit. Backpressure: nudges collapse into one watch
//! value, and a task waits until its connection's queue drained below half its cap before it reads
//! and queues the next page, so a slow client never grows an unbounded queue; history it fell behind
//! on stays in the board, and a cursor the board no longer keeps ends the subscription with a
//! `resync` update.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use goat2_contracts::{
    AgentSurfaceErrorCode, BOARD_READ_MAX_LIMIT, BOARD_WS_LIST_MAX, BOARD_WS_MAX_SUBSCRIPTIONS,
    BoardEpoch, BoardErrorBody, BoardErrorCode, BoardEvent, BoardId, BoardJoinInput,
    BoardJoinResult, BoardMembersInput, BoardPlanReadInput, BoardReadInput, BoardSubscription,
    BoardSummary, BoardSystemChange, BoardThreadBoard, BoardThreadBoards, BoardUpdate,
    BoardWsAction, BoardWsActionResult, ClientFrame, CommandError, CommandValue, HostFrame,
    ThreadId,
};
use goat2_host_ports::board::{
    BoardCaller, BoardEffectListenerId, BoardEffectiveWakePolicy, BoardEffects, BoardService,
    BoardServiceError, BoardServiceResult, BoardStore, HostBoardRuntime, PostOutcome,
    TombstoneOutcome,
};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::{Tx, send};
use crate::api::WsHost;

/// How often a watched board's summary is compared, for changes the effect hub does not announce,
/// and how long a subscription waits before it retries a read that failed.
pub(super) const BOARD_TICK: Duration = Duration::from_secs(2);
/// Board actions one connection runs at once; another is refused with `busy`.
pub(super) const BOARD_ACTIONS_IN_FLIGHT: usize = 4;

type Watched = HashMap<BoardId, Watch>;

struct Watch {
    nudge: watch::Sender<u64>,
    /// The summary the tick saw last (inner None: no board yet); None before its first look.
    seen: Option<Option<BoardSummary>>,
}

/// The router's board live view: the effect listener, the watched boards and their tick.
pub(crate) struct BoardHub {
    runtime: Arc<HostBoardRuntime>,
    watched: Arc<Mutex<Watched>>,
    listener: BoardEffectListenerId,
    ticker: Mutex<Option<JoinHandle<()>>>,
}

/// The listener registered on the host's effect hub; it only nudges.
struct Nudger(Weak<Mutex<Watched>>);

impl BoardEffects for Nudger {
    fn post_committed(&self, board_id: &BoardId, _outcome: &PostOutcome) {
        nudge(&self.0, board_id);
    }

    fn tombstoned(&self, board_id: &BoardId, _outcome: &TombstoneOutcome) {
        nudge(&self.0, board_id);
    }
}

fn nudge(watched: &Weak<Mutex<Watched>>, board_id: &BoardId) {
    if let Some(watched) = watched.upgrade()
        && let Some(watch) = watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(board_id)
    {
        watch.nudge.send_modify(|n| *n = n.wrapping_add(1));
    }
}

impl BoardHub {
    /// Registers the hub's listener on the runtime's effect hub; dropping the hub removes it.
    pub(crate) fn new(runtime: Arc<HostBoardRuntime>) -> Arc<Self> {
        let watched = Arc::new(Mutex::new(Watched::new()));
        let listener = runtime
            .effects()
            .register(Arc::new(Nudger(Arc::downgrade(&watched))));
        Arc::new(Self {
            runtime,
            watched,
            listener,
            ticker: Mutex::new(None),
        })
    }

    pub(crate) fn runtime(&self) -> &Arc<HostBoardRuntime> {
        &self.runtime
    }

    /// Nudges every task watching `board_id`.
    pub(crate) fn nudge(&self, board_id: &BoardId) {
        nudge(&Arc::downgrade(&self.watched), board_id);
    }

    /// Boards watched by at least one connection (tests).
    #[cfg(test)]
    pub(crate) fn watched_count(&self) -> usize {
        self.watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter(|watch| watch.nudge.receiver_count() > 0)
            .count()
    }

    /// A receiver nudged on every change of `board_id`; starts the tick on first use.
    fn watch(&self, board_id: &BoardId) -> watch::Receiver<u64> {
        let rx = self
            .watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(board_id.clone())
            .or_insert_with(|| Watch {
                nudge: watch::channel(0).0,
                seen: None,
            })
            .nudge
            .subscribe();
        let mut ticker = self.ticker.lock().unwrap_or_else(PoisonError::into_inner);
        if ticker.is_none() {
            *ticker = Some(tokio::spawn(tick(
                Arc::downgrade(&self.watched),
                Arc::downgrade(&self.runtime),
            )));
        }
        rx
    }
}

impl Drop for BoardHub {
    fn drop(&mut self) {
        self.runtime.effects().unregister(self.listener);
        if let Some(ticker) = self
            .ticker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            ticker.abort();
        }
    }
}

/// Every [BOARD_TICK]: forget boards nobody watches, and nudge a watched board whose summary changed.
async fn tick(watched: Weak<Mutex<Watched>>, runtime: Weak<HostBoardRuntime>) {
    loop {
        tokio::time::sleep(BOARD_TICK).await;
        let (Some(map), Some(runtime)) = (watched.upgrade(), runtime.upgrade()) else {
            return;
        };
        let boards: Vec<BoardId> = {
            let mut map = map.lock().unwrap_or_else(PoisonError::into_inner);
            map.retain(|_, watch| watch.nudge.receiver_count() > 0);
            map.keys().cloned().collect()
        };
        for board in boards {
            let id = board.clone();
            let Ok(summary) = runtime.with_store(move |store| store.summary(&id)).await else {
                continue;
            };
            let mut map = map.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(watch) = map.get_mut(&board)
                && watch.seen.as_ref() != Some(&summary)
            {
                // The first look nudges too: a change between a subscriber's first read and this look
                // would otherwise become the baseline. A nudge with nothing new costs one summary read.
                watch.nudge.send_modify(|n| *n = n.wrapping_add(1));
                watch.seen = Some(summary);
            }
        }
    }
}

/// One running subscription of a connection.
struct Sub {
    handle: JoinHandle<()>,
    /// False once replaced or unsubscribed: its queued frames are not written.
    live: Arc<AtomicBool>,
    req_id: String,
    /// The subscribe was answered (by the task, or by [BoardConn::remove] when it ended first).
    answered: Arc<AtomicBool>,
}

impl Sub {
    fn end(&self) {
        self.live.store(false, Ordering::SeqCst);
        self.handle.abort();
    }
}

/// One connection's board subscriptions and its action slots; dropping it (the connection closed)
/// ends every subscription.
pub(super) struct BoardConn {
    subs: HashMap<BoardId, Sub>,
    actions: Arc<tokio::sync::Semaphore>,
}

impl Default for BoardConn {
    fn default() -> Self {
        Self {
            subs: HashMap::new(),
            actions: Arc::new(tokio::sync::Semaphore::new(BOARD_ACTIONS_IN_FLIGHT)),
        }
    }
}

impl BoardConn {
    pub(super) fn count(&mut self) -> usize {
        self.subs.retain(|_, sub| !sub.handle.is_finished());
        self.subs.len()
    }

    pub(super) fn action_slot(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        self.actions.clone().try_acquire_owned().ok()
    }

    /// Ends the board's subscription; a subscribe it had not answered yet is answered `cancelled`.
    fn remove(&mut self, tx: &Tx, board_id: &BoardId) {
        if let Some(sub) = self.subs.remove(board_id) {
            sub.end();
            if !sub.answered.swap(true, Ordering::SeqCst) {
                send(
                    tx,
                    HostFrame::command_err(
                        sub.req_id,
                        CommandError {
                            code: AgentSurfaceErrorCode::Cancelled,
                            reason: "cancelled".into(),
                            message:
                                "the subscription was replaced or ended before it was answered"
                                    .into(),
                            retryable: false,
                            details: None,
                        },
                    ),
                );
            }
        }
    }
}

impl Drop for BoardConn {
    fn drop(&mut self) {
        for sub in self.subs.values() {
            sub.end();
        }
    }
}

/// A board frame taken off the connection's frame path.
pub(super) enum Taken {
    Subscribe {
        req_id: String,
        board_id: BoardId,
        after_seq: Option<u64>,
        epoch: Option<BoardEpoch>,
    },
    Unsubscribe {
        req_id: String,
        board_id: BoardId,
    },
    Action {
        req_id: String,
        action: BoardWsAction,
    },
}

/// Takes the board frames; any other frame comes back untouched.
#[allow(clippy::result_large_err)] // reason: returns the unmatched ClientFrame untouched, as codex_hooks::take_frame does
pub(super) fn take_frame(frame: ClientFrame) -> Result<Taken, ClientFrame> {
    match frame {
        ClientFrame::SubscribeBoard {
            machine: None,
            req_id,
            board_id,
            after_seq,
            epoch,
        } => Ok(Taken::Subscribe {
            req_id,
            board_id,
            after_seq,
            epoch,
        }),
        ClientFrame::UnsubscribeBoard {
            req_id,
            board_id,
            machine: None,
        } => Ok(Taken::Unsubscribe { req_id, board_id }),
        ClientFrame::BoardAction {
            req_id,
            action,
            machine: None,
            ..
        } => Ok(Taken::Action { req_id, action }),
        other => Err(other),
    }
}

/// Serves a board frame: subscriptions change `conn` at once; reads and actions run on their own task.
pub(super) fn serve(
    hub: Option<&Arc<BoardHub>>,
    host: Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut BoardConn,
    taken: Taken,
    remote_watches: usize,
) {
    let Some(hub) = hub.cloned() else {
        let req_id = match taken {
            Taken::Subscribe { req_id, .. }
            | Taken::Unsubscribe { req_id, .. }
            | Taken::Action { req_id, .. } => req_id,
        };
        send(
            tx,
            HostFrame::command_err(
                req_id,
                crate::api::command_error(
                    crate::api::Reason::NotAvailable,
                    "thread boards are not served by this host",
                ),
            ),
        );
        return;
    };
    match taken {
        Taken::Subscribe {
            req_id,
            board_id,
            after_seq,
            epoch,
        } => {
            conn.remove(tx, &board_id);
            if conn.count() + remote_watches >= BOARD_WS_MAX_SUBSCRIPTIONS {
                let error = BoardServiceError::new(
                    BoardErrorCode::RateLimited,
                    format!(
                        "a connection watches at most {BOARD_WS_MAX_SUBSCRIPTIONS} boards at once"
                    ),
                );
                send(tx, HostFrame::command_err(req_id, command_error(&error)));
                return;
            }
            let answer = Answer {
                tx: tx.clone(),
                req_id: req_id.clone(),
                answered: Arc::new(AtomicBool::new(false)),
            };
            let answered = answer.answered.clone();
            let tx = tx.tagged();
            let live = tx.live.clone().unwrap_or_default();
            let id = board_id.clone();
            let handle = tokio::spawn(async move {
                watch_board(hub, tx, answer, id, after_seq, epoch).await;
            });
            conn.subs.insert(
                board_id,
                Sub {
                    handle,
                    live,
                    req_id,
                    answered,
                },
            );
        }
        Taken::Unsubscribe { req_id, board_id } => {
            conn.remove(tx, &board_id);
            send(tx, HostFrame::command_ok(req_id, CommandValue::default()));
        }
        Taken::Action { req_id, action } => {
            let Some(slot) = conn.action_slot() else {
                let error = BoardServiceError::new(
                    BoardErrorCode::Busy,
                    format!(
                        "a connection runs at most {BOARD_ACTIONS_IN_FLIGHT} board actions at once"
                    ),
                );
                send(tx, HostFrame::command_err(req_id, command_error(&error)));
                return;
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let frame = match act(&hub, host.as_ref(), action).await {
                    Ok(result) => HostFrame::command_ok(
                        req_id,
                        CommandValue {
                            board_action: Some(Box::new(result)),
                            ..CommandValue::default()
                        },
                    ),
                    Err(error) => HostFrame::command_err(req_id, command_error(&error)),
                };
                drop(slot);
                send(&tx, frame);
            });
        }
    }
}

/// The answer a subscribe is owed, sent on the connection's own queue (never dropped with the
/// subscription), at most once.
struct Answer {
    tx: Tx,
    req_id: String,
    answered: Arc<AtomicBool>,
}

impl Answer {
    /// Sends the answer unless the subscription was already ended (and answered) by the connection.
    fn send(self, frame: impl FnOnce(String) -> HostFrame) -> bool {
        if self.answered.swap(true, Ordering::SeqCst) {
            return false;
        }
        send(&self.tx, frame(self.req_id));
        true
    }
}

/// A board refusal as a `command_result` error: the board code as `reason`, its body as `details`.
pub(super) fn command_error(error: &BoardServiceError) -> CommandError {
    let body = &error.body;
    let code = match body.code {
        BoardErrorCode::NotFound => AgentSurfaceErrorCode::NotFound,
        BoardErrorCode::NotMember | BoardErrorCode::Forbidden | BoardErrorCode::BroadcastDenied => {
            AgentSurfaceErrorCode::PermissionDenied
        }
        BoardErrorCode::InvalidInput
        | BoardErrorCode::PayloadTooLarge
        | BoardErrorCode::AttachmentRejected => AgentSurfaceErrorCode::InvalidRequest,
        BoardErrorCode::IdempotencyConflict
        | BoardErrorCode::EventCompacted
        | BoardErrorCode::PlanConflict
        | BoardErrorCode::StaleMembership => AgentSurfaceErrorCode::Conflict,
        BoardErrorCode::CursorExpired => AgentSurfaceErrorCode::Expired,
        BoardErrorCode::HopLimit
        | BoardErrorCode::LoopDetected
        | BoardErrorCode::Cooldown
        | BoardErrorCode::RateLimited => AgentSurfaceErrorCode::ResourceExhausted,
        BoardErrorCode::Busy => AgentSurfaceErrorCode::Unavailable,
        BoardErrorCode::Io => AgentSurfaceErrorCode::Internal,
        BoardErrorCode::CursorAhead
        | BoardErrorCode::EpochMismatch
        | BoardErrorCode::HistoryBlocked
        | BoardErrorCode::CrossedDeadlock
        | BoardErrorCode::NestedWait
        | BoardErrorCode::Tombstoned
        | BoardErrorCode::ReadOnly => AgentSurfaceErrorCode::FailedPrecondition,
    };
    let reason = serde_json::to_value(body.code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "board_error".to_owned());
    CommandError {
        code,
        reason,
        message: body.message.clone(),
        retryable: matches!(
            body.code,
            BoardErrorCode::Busy | BoardErrorCode::Cooldown | BoardErrorCode::RateLimited
        ),
        details: serde_json::to_value(body.as_ref()).ok(),
    }
}

fn retired(tx: &Tx) -> bool {
    tx.live
        .as_ref()
        .is_some_and(|live| !live.load(Ordering::SeqCst))
}

fn update(tx: &Tx, board_id: &BoardId, update: BoardUpdate) {
    send(
        tx,
        HostFrame::BoardUpdate {
            machine: None,
            board_id: board_id.clone(),
            update,
        },
    );
}

/// Ends the subscription with a `resync` update.
fn resync(tx: &Tx, board_id: &BoardId, error: BoardErrorBody) {
    update(
        tx,
        board_id,
        BoardUpdate::Resync {
            board_id: board_id.clone(),
            error,
        },
    );
}

/// Whether a read refusal means the live view lost its place (rather than a passing failure).
fn loses_place(code: BoardErrorCode) -> bool {
    matches!(
        code,
        BoardErrorCode::CursorExpired
            | BoardErrorCode::EpochMismatch
            | BoardErrorCode::CursorAhead
            | BoardErrorCode::NotFound
    )
}

/// Where a subscription stands.
struct Cursor {
    after_seq: u64,
    epoch: Option<BoardEpoch>,
    /// The summary last sent (or answered with the subscribe).
    summary: Option<BoardSummary>,
    /// The plan revision last sent (or the one the client already had); a failed plan read leaves it.
    plan_revision: Option<u64>,
}

/// What a catch-up left to do.
enum Step {
    /// Everything committed so far was sent: wait for the next nudge.
    Idle,
    /// A read failed for a passing reason: try again after [BOARD_TICK] (or at the next nudge).
    Retry,
    /// The subscription ended (a lost cursor, or the client left).
    Ended,
}

/// One subscription: answers the subscribe, then sends what commits after the cursor until the
/// connection unsubscribes, closes, or the cursor is lost.
async fn watch_board(
    hub: Arc<BoardHub>,
    tx: Tx,
    answer: Answer,
    board_id: BoardId,
    after_seq: Option<u64>,
    epoch: Option<BoardEpoch>,
) {
    // Watch first, so nothing committed between the first read and the first wait is missed.
    let mut nudges = hub.watch(&board_id);
    let service = hub.runtime().service_dyn();
    let summary = match service.summary(&BoardCaller::Person, &board_id).await {
        Ok(summary) => summary,
        Err(error) => {
            answer.send(|req_id| HostFrame::command_err(req_id, command_error(&error)));
            return;
        }
    };
    let mut cursor = match (after_seq, &summary) {
        (Some(seq), Some(_)) => {
            // Check the client's cursor before answering: a lost one is the subscribe's error.
            let probe = BoardReadInput {
                board_id: board_id.clone(),
                after_seq: Some(seq),
                epoch: epoch.clone(),
                limit: Some(1),
                query: None,
            };
            if let Err(error) = service.read(&BoardCaller::Person, probe).await {
                answer.send(|req_id| HostFrame::command_err(req_id, command_error(&error)));
                return;
            }
            Cursor {
                after_seq: seq,
                epoch,
                summary: None,
                plan_revision: None,
            }
        }
        (Some(_), None) => {
            let error = BoardServiceError::new(BoardErrorCode::NotFound, "no such board");
            answer.send(|req_id| HostFrame::command_err(req_id, command_error(&error)));
            return;
        }
        (None, Some(summary)) => Cursor {
            after_seq: summary.high_water,
            epoch: Some(summary.epoch.clone()),
            summary: Some(summary.clone()),
            plan_revision: Some(summary.plan_revision),
        },
        (None, None) => Cursor {
            after_seq: 0,
            epoch: None,
            summary: None,
            plan_revision: None,
        },
    };
    let subscription = BoardSubscription {
        board_id: board_id.clone(),
        summary,
        after_seq: cursor.after_seq,
    };
    // On the connection's own queue, before any update of this subscription (one queue, in order).
    let answered = answer.send(|req_id| {
        HostFrame::command_ok(
            req_id,
            CommandValue {
                board_subscription: Some(Box::new(subscription)),
                ..CommandValue::default()
            },
        )
    });
    if !answered {
        return;
    }
    loop {
        if retired(&tx) {
            return;
        }
        let changed = match catch_up(&service, &tx, &board_id, &mut cursor).await {
            Step::Ended => return,
            Step::Idle => nudges.changed().await,
            Step::Retry => tokio::select! {
                changed = nudges.changed() => changed,
                () = tokio::time::sleep(BOARD_TICK) => Ok(()),
            },
        };
        if changed.is_err() {
            return;
        }
    }
}

/// Sends everything committed after the cursor, then the plan and summary when they changed.
async fn catch_up(
    service: &Arc<dyn BoardService>,
    tx: &Tx,
    board_id: &BoardId,
    cursor: &mut Cursor,
) -> Step {
    let before = match service.summary(&BoardCaller::Person, board_id).await {
        Ok(Some(summary)) => summary,
        // Not created yet: its creation or first post nudges (or the tick sees it).
        Ok(None) => return Step::Idle,
        Err(error) => {
            tracing::warn!(code = ?error.code(), "board live summary failed; retrying");
            return Step::Retry;
        }
    };
    let epoch = cursor.epoch.get_or_insert_with(|| before.epoch.clone());
    if *epoch != before.epoch {
        let mut body = BoardErrorBody::new(
            BoardErrorCode::EpochMismatch,
            "the board's history was replaced; read it again from the start",
        );
        body.current_epoch = Some(before.epoch);
        resync(tx, board_id, body);
        return Step::Ended;
    }
    let epoch = epoch.clone();
    while before.high_water > cursor.after_seq {
        tx.wait_drained().await;
        if retired(tx) {
            return Step::Ended;
        }
        let input = BoardReadInput {
            board_id: board_id.clone(),
            after_seq: Some(cursor.after_seq),
            epoch: Some(epoch.clone()),
            limit: Some(BOARD_READ_MAX_LIMIT),
            query: None,
        };
        let page = match service.read(&BoardCaller::Person, input).await {
            Ok(page) => page,
            Err(error) if loses_place(error.code()) => {
                resync(tx, board_id, *error.body);
                return Step::Ended;
            }
            Err(error) => {
                tracing::warn!(code = ?error.code(), "board live read failed; retrying");
                return Step::Retry;
            }
        };
        for event in page.events {
            send_event(service, tx, board_id, event).await;
        }
        cursor.after_seq = cursor.after_seq.max(page.next_after_seq);
        if !page.more {
            break;
        }
    }
    let after = match service.summary(&BoardCaller::Person, board_id).await {
        Ok(Some(summary)) => summary,
        Ok(None) => return Step::Idle,
        Err(_) => return Step::Retry,
    };
    let mut step = Step::Idle;
    if after.plan_revision > 0 && cursor.plan_revision != Some(after.plan_revision) {
        let input = BoardPlanReadInput {
            board_id: board_id.clone(),
        };
        match service.plan_read(&BoardCaller::Person, input).await {
            Ok(read) => {
                cursor.plan_revision = Some(read.plan.revision);
                update(tx, board_id, BoardUpdate::Plan { plan: read.plan });
            }
            Err(_) => step = Step::Retry,
        }
    }
    if cursor.summary.as_ref() != Some(&after) {
        update(
            tx,
            board_id,
            BoardUpdate::Summary {
                summary: after.clone(),
            },
        );
        cursor.summary = Some(after);
    }
    step
}

/// Sends one event, and the membership it changed when it is a join or a leave.
async fn send_event(
    service: &Arc<dyn BoardService>,
    tx: &Tx,
    board_id: &BoardId,
    event: BoardEvent,
) {
    let membership = match &event.system {
        Some(BoardSystemChange::MemberJoined { membership }) => Some(membership.clone()),
        Some(BoardSystemChange::MemberLeft { member_id, .. }) => {
            let input = BoardMembersInput {
                board_id: board_id.clone(),
                include_inactive: true,
            };
            service
                .members(&BoardCaller::Person, input)
                .await
                .ok()
                .and_then(|members| {
                    members
                        .members
                        .into_iter()
                        .find(|member| &member.member_id == member_id)
                })
        }
        _ => None,
    };
    update(
        tx,
        board_id,
        BoardUpdate::Event {
            event: Box::new(event),
        },
    );
    if let Some(membership) = membership {
        update(tx, board_id, BoardUpdate::Member { membership });
    }
}

/// Runs one action as the person.
async fn act(
    hub: &BoardHub,
    host: &dyn WsHost,
    action: BoardWsAction,
) -> BoardServiceResult<BoardWsActionResult> {
    let service = hub.runtime().service_dyn();
    let person = BoardCaller::Person;
    Ok(match action {
        BoardWsAction::Post { input } => {
            let _write = host
                .begin_board_write(&input.board_id)
                .await
                .map_err(|reason| {
                    BoardServiceError::new(
                        BoardErrorCode::Busy,
                        format!("This board's Hub takes no writes now ({reason}); retry"),
                    )
                })?;
            BoardWsActionResult::Post {
                result: Box::new(service.post(&person, input).await?),
            }
        }
        BoardWsAction::Ack { input } => BoardWsActionResult::Ack {
            result: Box::new(service.ack(&person, input).await?),
        },
        BoardWsAction::Join { input } => BoardWsActionResult::Join {
            result: Box::new(service.join(&person, input).await?),
        },
        BoardWsAction::Leave { input } => {
            let board_id = input.board_id.clone();
            let result = service.leave(&person, input).await?;
            hub.nudge(&board_id);
            BoardWsActionResult::Leave {
                result: Box::new(result),
            }
        }
        BoardWsAction::PlanUpdate { input } => {
            let board_id = input.board_id.clone();
            let result = service.plan_update(&person, input).await?;
            hub.nudge(&board_id);
            BoardWsActionResult::PlanUpdate {
                result: Box::new(result),
            }
        }
        BoardWsAction::Read { input } => BoardWsActionResult::Read {
            result: Box::new(service.read(&person, input).await?),
        },
        BoardWsAction::Members { input } => BoardWsActionResult::Members {
            result: Box::new(service.members(&person, input).await?),
        },
        BoardWsAction::PlanRead { input } => BoardWsActionResult::PlanRead {
            result: Box::new(service.plan_read(&person, input).await?),
        },
        BoardWsAction::Summary { board_id } => BoardWsActionResult::Summary {
            summary: service.summary(&person, &board_id).await?.map(Box::new),
            board_id,
        },
        BoardWsAction::ListForThread { thread_id } => BoardWsActionResult::ListForThread {
            result: Box::new(list_for_thread(hub.runtime(), thread_id).await?),
        },
        BoardWsAction::JoinThread {
            board_id,
            thread_id,
        } => {
            let result = join_thread(hub.runtime(), host, &board_id, thread_id).await?;
            hub.nudge(&board_id);
            BoardWsActionResult::JoinThread {
                result: Box::new(result),
            }
        }
    })
}

/// The person enrols `thread_id` on the owner's board as an explicit member (it sees nothing posted
/// before its join). Both threads must exist here and share a partition; the board is created when
/// the owner has none yet.
async fn join_thread(
    runtime: &HostBoardRuntime,
    host: &dyn WsHost,
    board_id: &BoardId,
    thread_id: ThreadId,
) -> BoardServiceResult<BoardJoinResult> {
    let Some(owner) = board_id.owner_thread_id() else {
        return Err(BoardServiceError::new(
            BoardErrorCode::InvalidInput,
            "invalid board id",
        ));
    };
    if owner == thread_id {
        return Err(BoardServiceError::new(
            BoardErrorCode::InvalidInput,
            "the owner is already on its own board",
        ));
    }
    let threads = host.store();
    for (thread, role) in [(&owner, "owner"), (&thread_id, "thread")] {
        if threads.card(thread).is_none() {
            return Err(BoardServiceError::new(
                BoardErrorCode::NotFound,
                format!("no such {role} thread on this host"),
            ));
        }
    }
    let partition_of = |thread| {
        host.board_partition(thread).ok_or_else(|| {
            BoardServiceError::new(
                BoardErrorCode::Forbidden,
                "cannot determine board trust partition",
            )
        })
    };
    let partition = partition_of(&thread_id)?;
    let owner_partition = partition_of(&owner)?;
    if partition != owner_partition {
        return Err(BoardServiceError::new(
            BoardErrorCode::Forbidden,
            "the thread and the board's owner are in different trust partitions",
        ));
    }
    let service = runtime.service_dyn();
    // An existing board may have been created before joins checked lineage. Verify
    // the owner's stored partition too, even if both threads now agree.
    let owner_caller = BoardCaller::thread(owner.clone(), owner_partition);
    if service.summary(&owner_caller, board_id).await?.is_none() {
        runtime
            .create_board(
                owner,
                owner_partition,
                BoardEffectiveWakePolicy::for_new_board(None),
            )
            .await?;
    }
    let caller = BoardCaller::thread(thread_id, partition);
    service
        .join(
            &caller,
            BoardJoinInput {
                board_id: board_id.clone(),
            },
        )
        .await
}

/// The boards `thread_id` owns or is an active member of: its own first, then by board id.
async fn list_for_thread(
    runtime: &HostBoardRuntime,
    thread_id: ThreadId,
) -> BoardServiceResult<BoardThreadBoards> {
    let root = runtime.threads_root().to_path_buf();
    let mut candidates = runtime
        .with_store(move |_| {
            let mut boards = Vec::new();
            let entries = match std::fs::read_dir(&root) {
                Ok(entries) => entries,
                // No thread has a folder yet: no boards.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(boards),
                Err(error) => return Err(error.into()),
            };
            {
                for entry in entries {
                    let entry = entry?;
                    let name = entry.file_name();
                    let Some(name) = name.to_str() else { continue };
                    // A board folder is a real folder; a link is never followed.
                    let is_dir = std::fs::symlink_metadata(entry.path().join("board"))
                        .is_ok_and(|meta| meta.is_dir());
                    if is_dir {
                        boards.push(BoardId::for_owner(&ThreadId::new(name)));
                    }
                }
            }
            Ok(boards)
        })
        .await?;
    let own = BoardId::for_owner(&thread_id);
    candidates.sort_by_key(|board| (board != &own, board.clone()));
    let service = runtime.service_dyn();
    let mut boards = Vec::new();
    let mut truncated = false;
    for board_id in candidates {
        let input = BoardMembersInput {
            board_id: board_id.clone(),
            include_inactive: false,
        };
        let members = match service.members(&BoardCaller::Person, input).await {
            Ok(members) => members,
            // A folder that holds no readable board (removed meanwhile, or not a board) is skipped;
            // a storage failure is the caller's error, never a silently shorter list.
            Err(error) if error.code() == BoardErrorCode::NotFound => continue,
            Err(error) => return Err(error),
        };
        let Some(membership) = members
            .members
            .into_iter()
            .find(|member| member.thread_key == thread_id)
        else {
            continue;
        };
        let Ok(Some(summary)) = service.summary(&BoardCaller::Person, &board_id).await else {
            continue;
        };
        if boards.len() == BOARD_WS_LIST_MAX {
            truncated = true;
            break;
        }
        boards.push(BoardThreadBoard {
            summary,
            membership,
        });
    }
    Ok(BoardThreadBoards {
        thread_id,
        boards,
        truncated,
    })
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;
