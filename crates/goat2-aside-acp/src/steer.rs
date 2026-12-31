//! Messages sent while a turn runs (steers): each is a `session/prompt` of its own.
//!
//! The client ends its turn on the answer to its newest prompt. So the prompt that is open gets the
//! turn's result, and a steer Aside took becomes the open one: the prompt before it is answered then. A
//! steer Aside refused is answered with an error while an earlier prompt is still open.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::Instant;

use crate::catalog::TransportMode;
use crate::errors::{AsideError, ERR_REQUEST_CANCELLED};
use crate::proactive;
use crate::prompt::ExtractedPrompt;
use crate::server::ServerContext;

pub(crate) const END_TURN: &str = "end_turn";
pub(crate) const CANCELLED: &str = "cancelled";

/// Longest wait for a turn that just started to have a session a steer can reach.
const SESSION_WAIT: Duration = Duration::from_secs(30);
/// The client settles every answer in a task of its own. A refusal that settles after the turn's result
/// would fail the turn, so the result keeps this distance.
const REFUSAL_LEAD: Duration = Duration::from_millis(50);

struct Steer {
    id: Option<Value>,
    params: Arc<Value>,
}

/// A steer that has to run again.
struct Rerun {
    steer: Steer,
    /// It is the open prompt already.
    open: bool,
}

#[derive(Default)]
struct Prompts {
    /// The request that gets the turn's result. None for a prompt sent as a notification.
    open: Option<Value>,
    waiting: VecDeque<Steer>,
    /// The steer on its way to Aside.
    dispatched: Option<Steer>,
    /// The open prompt is a steer Aside confirmed, but the turn has not shown yet that it went on.
    unproven: Option<Steer>,
    rerun: Option<Rerun>,
    /// What the person said in the steers Aside took.
    taken: Vec<String>,
    refused_at: Option<Instant>,
    closed: bool,
}

/// The prompts one running turn answers. A withdrawal and a dispatch take the same lock, so a steer is
/// either taken back or sent.
pub(crate) struct TurnPrompts {
    prompts: Mutex<Prompts>,
    changed: Notify,
    writer: mpsc::UnboundedSender<Value>,
}

impl TurnPrompts {
    pub(crate) fn new(open: Option<Value>, writer: mpsc::UnboundedSender<Value>) -> Arc<Self> {
        Arc::new(Self {
            prompts: Mutex::new(Prompts {
                open,
                ..Prompts::default()
            }),
            changed: Notify::new(),
            writer,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Prompts> {
        self.prompts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answer(&self, id: Option<Value>, result: Result<&str, Value>) {
        let Some(id) = id else { return };
        let _ = self.writer.send(match result {
            Ok(stop_reason) => {
                json!({ "jsonrpc": "2.0", "id": id, "result": { "stopReason": stop_reason } })
            }
            Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
        });
    }

    /// The turn is over. It closes only under the lock of ServerContext::active_turns, or with its task.
    pub(crate) fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Queues a steer. False when the turn is over.
    pub(crate) fn push(&self, id: Option<Value>, params: Arc<Value>) -> bool {
        let mut prompts = self.lock();
        if prompts.closed {
            return false;
        }
        prompts.waiting.push_back(Steer { id, params });
        drop(prompts);
        self.changed.notify_one();
        true
    }

    /// `$/cancel_request`: takes back a steer nobody dispatched yet. False when there is none.
    pub(crate) fn withdraw(&self, id: &Value) -> bool {
        let mut prompts = self.lock();
        let found = prompts
            .waiting
            .iter()
            .position(|steer| steer.id.as_ref() == Some(id));
        let Some(steer) = found.and_then(|index| prompts.waiting.remove(index)) else {
            return false;
        };
        prompts.refused_at = Some(Instant::now());
        let error = json!({ "code": ERR_REQUEST_CANCELLED, "message": "Request cancelled" });
        self.answer(steer.id, Err(error));
        true
    }

    /// Waits until a steer can be dispatched. One goes out at a time, so they arrive in order.
    async fn waiting(&self) {
        loop {
            let changed = self.changed.notified();
            {
                let prompts = self.lock();
                if prompts.dispatched.is_none()
                    && prompts.unproven.is_none()
                    && !prompts.waiting.is_empty()
                {
                    return;
                }
            }
            changed.await;
        }
    }

    /// Dispatches the next steer. None when it was taken back meanwhile.
    fn dispatch(&self) -> Option<Arc<Value>> {
        let mut prompts = self.lock();
        if prompts.dispatched.is_none() {
            prompts.dispatched = prompts.waiting.pop_front();
        }
        prompts
            .dispatched
            .as_ref()
            .map(|steer| Arc::clone(&steer.params))
    }

    /// Aside took the dispatched steer: the turn goes on under it.
    pub(crate) fn taken(&self, said: Option<String>) {
        self.confirmed();
        self.proven(said);
    }

    /// Aside confirmed the dispatched steer, which is the open prompt from now on. It says so for a
    /// session whose turn just ended too, so the steer is kept until [Self::proven].
    pub(crate) fn confirmed(&self) {
        let mut prompts = self.lock();
        if let Some(steer) = prompts.dispatched.take() {
            let before = std::mem::replace(&mut prompts.open, steer.id.clone());
            prompts.unproven = Some(steer);
            self.answer(before, Ok(END_TURN));
        }
    }

    /// The turn went on after the confirmed steer.
    pub(crate) fn proven(&self, said: Option<String>) {
        let mut prompts = self.lock();
        if prompts.unproven.take().is_some() {
            prompts.taken.extend(said);
        }
        drop(prompts);
        self.changed.notify_one();
    }

    /// The dispatched steer did not reach the turn, which goes on without it.
    pub(crate) fn refused(&self, error: &AsideError) {
        let mut prompts = self.lock();
        if let Some(steer) = prompts.dispatched.take() {
            prompts.refused_at = Some(Instant::now());
            self.answer(steer.id, Err(error.to_rpc_error()));
        }
        drop(prompts);
        self.changed.notify_one();
    }

    /// The turn ended while a steer was on its way or not proven yet. Aside may work on it with nobody
    /// following, so the session is stopped and the steer runs again.
    pub(crate) fn leave_unconfirmed(&self) {
        let mut prompts = self.lock();
        prompts.rerun = match prompts.unproven.take() {
            Some(steer) => Some(Rerun { steer, open: true }),
            None => prompts
                .dispatched
                .take()
                .map(|steer| Rerun { steer, open: false }),
        };
    }

    pub(crate) fn is_unconfirmed(&self) -> bool {
        self.lock().rerun.is_some()
    }

    /// A steer was sent to Aside in this turn.
    pub(crate) fn steered(&self) -> bool {
        let prompts = self.lock();
        prompts.dispatched.is_some() || prompts.unproven.is_some() || !prompts.taken.is_empty()
    }

    pub(crate) fn take_said(&self) -> Vec<String> {
        std::mem::take(&mut self.lock().taken)
    }

    /// After a clean end: the steer to run again, which is the open prompt now. One that was never sent
    /// is not in here: it goes back to the client, which queues it where the person sees it.
    pub(crate) fn next_run(&self) -> Option<Arc<Value>> {
        let mut prompts = self.lock();
        let Rerun { steer, open } = prompts.rerun.take()?;
        if !open {
            let before = std::mem::replace(&mut prompts.open, steer.id);
            self.answer(before, Ok(END_TURN));
        }
        Some(steer.params)
    }

    /// Takes no more steers, and answers those that did not get into the turn.
    pub(crate) fn close(&self, cancelled: bool) {
        let mut prompts = self.lock();
        prompts.closed = true;
        let rerun = prompts.rerun.take().filter(|rerun| !rerun.open);
        let sent = rerun
            .map(|rerun| rerun.steer)
            .or_else(|| prompts.dispatched.take());
        for steer in sent.into_iter().chain(std::mem::take(&mut prompts.waiting)) {
            if cancelled {
                self.answer(steer.id, Ok(CANCELLED));
            } else {
                prompts.refused_at = Some(Instant::now());
                let error = AsideError::internal("The turn ended before Aside took this message.");
                self.answer(steer.id, Err(error.to_rpc_error()));
            }
        }
    }

    /// The turn's result, for the prompt that is open.
    pub(crate) async fn finish(&self, result: Result<String, AsideError>) {
        let refused_at = self.lock().refused_at;
        if let Some(at) = refused_at {
            tokio::time::sleep_until(at + REFUSAL_LEAD).await;
        }
        let open = self.lock().open.take();
        match result {
            Ok(stop_reason) => self.answer(open, Ok(&stop_reason)),
            Err(error) => self.answer(open, Err(error.to_rpc_error())),
        }
    }
}

/// The steers of a turn, ready to send, and where their outcome goes.
pub(crate) struct SteerIntake {
    pub(crate) ready: mpsc::Receiver<ExtractedPrompt>,
    pub(crate) prompts: Arc<TurnPrompts>,
}

/// Prepares the steers of one turn until `over`. Runs beside the turn, as a command in a steer may ask
/// Aside something.
pub(crate) struct SteerFeed<'a> {
    pub(crate) ctx: &'a ServerContext,
    pub(crate) session_id: &'a str,
    pub(crate) transport: TransportMode,
    pub(crate) prompts: &'a TurnPrompts,
    pub(crate) ready: mpsc::Sender<ExtractedPrompt>,
    /// True once Aside has the session of this turn.
    pub(crate) reachable: watch::Receiver<bool>,
    pub(crate) over: watch::Receiver<bool>,
    pub(crate) cancel: watch::Receiver<bool>,
}

impl SteerFeed<'_> {
    pub(crate) async fn run(mut self) {
        loop {
            tokio::select! {
                biased;
                () = raised(&mut self.over) => return,
                () = self.prompts.waiting() => {}
            }
            // It stays with the waiting ones meanwhile, so it can still be taken back.
            let reachable = tokio::select! {
                biased;
                () = raised(&mut self.over) => return,
                reached = tokio::time::timeout(SESSION_WAIT, raised(&mut self.reachable)) => {
                    reached.is_ok()
                }
            };
            let Some(params) = self.prompts.dispatch() else {
                continue;
            };
            if !reachable {
                self.prompts.refused(&AsideError::offline(
                    "Aside has not opened the session of the running turn yet.",
                ));
                continue;
            }
            let mut cancel = self.cancel.clone();
            let prepared = tokio::select! {
                biased;
                () = raised(&mut cancel) => return,
                prepared = self.prepare(&params) => prepared,
            };
            match prepared {
                Ok(Some(prompt)) => {
                    if self.ready.send(prompt).await.is_err() {
                        return;
                    }
                }
                Ok(None) => self.prompts.taken(None),
                Err(error) => self.prompts.refused(&error),
            }
        }
    }

    /// What to send to Aside, or None when the steer was a command and is done.
    async fn prepare(&self, params: &Value) -> Result<Option<ExtractedPrompt>, AsideError> {
        let prompt = ExtractedPrompt::for_aside(params, &self.ctx.config)?;
        let new_options = proactive::starts_task(&prompt);
        if new_options && self.transport == TransportMode::CliFallback {
            return Err(AsideError::invalid_selection(
                "The Aside CLI takes proactive mode only with a new turn.",
            ));
        }
        let left = proactive::run_command(self.ctx, self.session_id, prompt).await?;
        if new_options {
            self.ctx.push_selection(self.session_id).await;
        }
        Ok(left)
    }
}

/// Waits until the flag is true. Never returns when nobody can raise it any more.
pub(crate) async fn raised(flag: &mut watch::Receiver<bool>) {
    if flag.wait_for(|raised| *raised).await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn() -> (Arc<TurnPrompts>, mpsc::UnboundedReceiver<Value>) {
        let (writer, sent) = mpsc::unbounded_channel();
        (TurnPrompts::new(Some(json!(1)), writer), sent)
    }

    fn steer(turn: &TurnPrompts, id: u64) {
        let params = json!({ "prompt": [{ "type": "text", "text": "hi" }] });
        assert!(turn.push(Some(json!(id)), Arc::new(params)));
    }

    /// The answers so far: each request with its stop reason or error code.
    fn answered(sent: &mut mpsc::UnboundedReceiver<Value>) -> Vec<(u64, String)> {
        std::iter::from_fn(|| sent.try_recv().ok())
            .map(|answer| {
                let id = answer["id"].as_u64().expect("id");
                match answer["result"]["stopReason"].as_str() {
                    Some(stop) => (id, stop.to_owned()),
                    None => (id, answer["error"]["code"].to_string()),
                }
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_result_keeps_its_distance_from_a_refusal() {
        let (turn, mut sent) = turn();
        steer(&turn, 2);
        steer(&turn, 3);
        assert!(turn.withdraw(&json!(3)));
        assert!(turn.dispatch().is_some());
        assert!(!turn.withdraw(&json!(2)), "it is on its way");
        turn.refused(&AsideError::internal("no"));
        assert_eq!(
            answered(&mut sent),
            [(3, "-32800".into()), (2, "-32603".into())]
        );
        let before = Instant::now();
        turn.close(false);
        turn.finish(Ok(END_TURN.to_owned())).await;
        assert!(before.elapsed() >= REFUSAL_LEAD);
        assert_eq!(answered(&mut sent), [(1, END_TURN.into())]);
        assert!(!turn.push(None, Arc::default()), "the turn is over");
    }

    #[test]
    fn only_a_steer_aside_may_have_runs_again() {
        let (turn, mut sent) = turn();
        steer(&turn, 2);
        steer(&turn, 3);
        turn.dispatch();
        turn.confirmed();
        assert_eq!(answered(&mut sent), [(1, END_TURN.into())]);
        turn.leave_unconfirmed();
        assert!(turn.next_run().is_some());
        assert!(turn.next_run().is_none(), "the other was never sent");
        assert_eq!(answered(&mut sent), [], "it is the open prompt already");
        turn.close(false);
        assert_eq!(answered(&mut sent), [(3, "-32603".into())]);
    }

    /// The turn never gets a session: the steer is refused after a bounded wait.
    #[tokio::test(start_paused = true)]
    async fn a_steer_does_not_wait_for_a_session_without_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (writer, _updates) = mpsc::unbounded_channel();
        let ctx = ServerContext::new(
            crate::config::AsideAcpConfig {
                state_dir: dir.path().to_path_buf(),
                models_config_path: dir.path().join("none.toml"),
                ..crate::config::AsideAcpConfig::for_test()
            },
            writer,
        );
        let (turn, mut sent) = turn();
        steer(&turn, 2);
        let (_reached, reachable) = watch::channel(false);
        let (over_tx, over) = watch::channel(false);
        let (_cancel, cancel) = watch::channel(false);
        let feed = SteerFeed {
            ctx: &ctx,
            session_id: "acp",
            transport: TransportMode::CliFallback,
            prompts: &turn,
            ready: mpsc::channel(1).0,
            reachable,
            over,
            cancel,
        };
        let refused = async {
            tokio::time::sleep(SESSION_WAIT + Duration::from_secs(1)).await;
            let _ = over_tx.send(true);
        };
        tokio::join!(feed.run(), refused);
        assert_eq!(answered(&mut sent), [(2, "-32603".into())]);
    }
}
