//! Live turn progress in chat channels: what the bot is doing now, in one message per conversation, for personal and
//! one-click connections alike.
//!
//! [projector] reads the thread's live events, [machine] decides, [render] writes the words, and a [LiveTransport]
//! sends them. One task per conversation owns every write. Everything here is best effort: the durable outbox alone
//! delivers answers, and nothing here delays it. Only [hop] knows how a connection reaches its platform.

pub(crate) mod discord;
#[cfg(test)]
pub(crate) mod discord_fake;
pub(crate) mod hop;
pub(crate) mod hop_discord;
mod ledger;
mod machine;
mod projector;
mod render;
pub(crate) mod slack;
mod status;
pub(crate) mod telegram;
pub(crate) mod telegram_draft;
mod transport;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::ThreadId;
use goat2_host_api::ThreadLive;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use ledger::{Ledger, Posted};
use machine::{Action, Machine, Step};
use projector::{Phase, Projector, Signal, TurnView};
use render::Closing;
use transport::Breaker;

use crate::unified_runtime::AcceptedInbound;

pub(crate) use machine::ReplyState;
pub(crate) use render::{Detail, Lang};
pub(crate) use transport::{Cadence, HopError, LiveChange, LiveHandle, LiveTransport, Outcome};

/// `off` keeps typing and the fixed working message with its Stop button, without phases or plans.
const SWITCH_ENV: &str = "GOAT2_CHANNEL_LIVE_PROGRESS";
/// Conversations followed at once on one host.
pub(crate) const MAX_FOLLOWED: usize = 2048;
/// Live updates of one run end here; the message and its Stop button stay.
const LIVE_MAX: Duration = Duration::from_secs(2 * 60 * 60);
const CALL_MAX: Duration = Duration::from_secs(20);
const WATCH_MAX: Duration = Duration::from_secs(5);
const SHUTDOWN_MAX: Duration = Duration::from_secs(2);
const SWEEP_ATTEMPTS: u32 = 5;
const SWEEP_RETRY: Duration = Duration::from_secs(60);

/// What the engine asks the host about a thread.
#[async_trait]
pub(crate) trait LiveSource: Send + Sync {
    /// The thread's live events; None when this host may not show them.
    async fn watch(&self, thread: &ThreadId) -> Option<broadcast::Receiver<ThreadLive>>;
    /// A run is active or input is queued.
    async fn busy(&self, thread: &ThreadId) -> bool;
    /// Checked before anything derived from the thread is written.
    fn output_ok(&self, thread: &ThreadId) -> bool;
    /// The outbox state of the answers written since `since_ms`.
    fn reply_state(&self, thread: &ThreadId, since_ms: u64) -> ReplyState;
}

/// One conversation to follow.
pub(crate) struct Follow {
    pub(crate) thread: ThreadId,
    pub(crate) platform: &'static str,
    pub(crate) connection: String,
    /// The chat's address, as the platform file reads it back for [LiveProgress::sweep].
    pub(crate) channel: String,
    /// Wall clock just before the person's message was delivered.
    pub(crate) since_ms: u64,
    pub(crate) lang: Lang,
    pub(crate) detail: Detail,
    pub(crate) source: Arc<dyn LiveSource>,
    pub(crate) transport: Arc<dyn LiveTransport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Supersede,
    Hold,
    Release,
    Close(Closing),
    /// End without another write.
    Cancel,
}

struct Task {
    thread: String,
    connection: String,
    commands: mpsc::UnboundedSender<Command>,
    read: watch::Sender<u64>,
    handle: JoinHandle<()>,
}

#[derive(Default)]
struct Registry {
    tasks: HashMap<u64, Task>,
    by_thread: HashMap<String, u64>,
    breakers: HashMap<String, Arc<Mutex<Breaker>>>,
    /// Messages a live task still answers for.
    owned: HashSet<Posted>,
    swept: HashSet<(&'static str, String)>,
    /// Tasks beside the followed conversations ([LiveProgress::spawn]).
    beside: Vec<JoinHandle<()>>,
    closed: bool,
}

/// Every followed conversation of one host.
pub(crate) struct LiveProgress {
    registry: Mutex<Registry>,
    ledger: Ledger,
    next_id: AtomicU64,
    details: bool,
}

impl LiveProgress {
    pub(crate) fn open(data_dir: &Path) -> Self {
        let off = std::env::var(SWITCH_ENV).is_ok_and(|v| v.trim().eq_ignore_ascii_case("off"));
        Self::with(Ledger::open(data_dir), !off)
    }

    fn with(ledger: Ledger, details: bool) -> Self {
        Self {
            registry: Mutex::default(),
            ledger,
            next_id: AtomicU64::new(1),
            details,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The id of a conversation about to be followed.
    pub(crate) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Follows a conversation, taking over from an earlier message in the same thread. False when the host follows
    /// too many already or is shutting down.
    pub(crate) fn follow(self: &Arc<Self>, id: u64, follow: Follow) -> bool {
        let (commands, command_rx) = mpsc::unbounded_channel();
        let (read, read_rx) = watch::channel(0);
        let mut registry = self.lock();
        if registry.closed || registry.tasks.len() >= MAX_FOLLOWED {
            return false;
        }
        let thread = follow.thread.as_str().to_owned();
        let connection = follow.connection.clone();
        if let Some(old) = registry.by_thread.insert(thread.clone(), id)
            && let Some(task) = registry.tasks.get(&old)
        {
            let _ = task.commands.send(Command::Supersede);
        }
        let live = Arc::clone(self);
        let handle = tokio::spawn(async move {
            live.run(follow, command_rx, read_rx).await;
            live.ended(id);
        });
        registry.tasks.insert(
            id,
            Task {
                thread,
                connection,
                commands,
                read,
                handle,
            },
        );
        true
    }

    /// Whether an accepted message gets its own progress. A redelivered one only while its thread
    /// works with nothing shown for it (a restart): else the progress is there, or the turn is over.
    pub(crate) fn wanted(&self, accepted: AcceptedInbound<'_>) -> bool {
        !accepted.repeated || (accepted.running && self.current(accepted.thread).is_none())
    }

    /// What a run does is shown while it works ([SWITCH_ENV]).
    pub(crate) fn details(&self) -> bool {
        self.details
    }

    /// The followed conversation of a thread.
    pub(crate) fn current(&self, thread: &ThreadId) -> Option<u64> {
        self.lock().by_thread.get(thread.as_str()).copied()
    }

    /// Runs a task that ends with this host's channels at the latest. False once they are closed.
    pub(crate) fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) -> bool {
        let mut registry = self.lock();
        if registry.closed {
            return false;
        }
        registry.beside.retain(|task| !task.is_finished());
        registry.beside.push(tokio::spawn(work));
        true
    }

    fn ended(&self, id: u64) {
        let mut registry = self.lock();
        if let Some(task) = registry.tasks.remove(&id)
            && registry.by_thread.get(&task.thread) == Some(&id)
        {
            registry.by_thread.remove(&task.thread);
        }
    }

    fn send(&self, id: u64, command: Command) {
        if let Some(task) = self.lock().tasks.get(&id) {
            let _ = task.commands.send(command);
        }
    }

    /// Stop was pressed: nothing is written until [Self::stopped] or [Self::stop_refused].
    pub(crate) fn stopping(&self, id: u64) {
        self.send(id, Command::Hold);
    }

    pub(crate) fn stop_refused(&self, id: u64) {
        self.send(id, Command::Release);
    }

    pub(crate) fn stopped(&self, id: u64, interrupted: bool) {
        self.send(
            id,
            Command::Close(if interrupted {
                Closing::Stopped
            } else {
                Closing::AlreadyFinished
            }),
        );
    }

    /// The outbox has read the thread's log up to `seq` and queued every answer it found.
    pub(crate) fn outbox_read(&self, thread: &ThreadId, seq: u64) {
        let registry = self.lock();
        if let Some(task) = registry
            .by_thread
            .get(thread.as_str())
            .and_then(|id| registry.tasks.get(id))
        {
            task.read.send_if_modified(|at| {
                let newer = seq > *at;
                *at = seq.max(*at);
                newer
            });
        }
    }

    /// The connection was set up again, perhaps with another token: start over with it.
    pub(crate) fn forget_failures(&self, connection: &str) {
        let mut registry = self.lock();
        registry.breakers.remove(connection);
        registry.swept.retain(|(_, known)| known != connection);
    }

    /// The connection is about to stop: its messages leave while it can still be reached.
    pub(crate) async fn leave_connection(&self, connection: &str) {
        self.forget_failures(connection);
        let leaving: Vec<_> = self
            .lock()
            .tasks
            .values()
            .filter(|task| task.connection == connection)
            .map(|task| task.commands.clone())
            .collect();
        for task in &leaving {
            let _ = task.send(Command::Supersede);
        }
        let gone = async {
            for task in &leaving {
                task.closed().await;
            }
        };
        let _in_time = tokio::time::timeout(SHUTDOWN_MAX, gone).await;
    }

    /// Ends every task without another write. What stays in a chat is deleted at the next start.
    pub(crate) fn cancel_all(&self) -> Vec<JoinHandle<()>> {
        let mut registry = self.lock();
        registry.closed = true;
        registry.by_thread.clear();
        let beside = std::mem::take(&mut registry.beside);
        for task in &beside {
            task.abort();
        }
        registry
            .tasks
            .drain()
            .map(|(_, task)| {
                let _ = task.commands.send(Command::Cancel);
                task.handle
            })
            .chain(beside)
            .collect()
    }

    /// [Self::cancel_all], letting a call in flight finish so its message is remembered.
    pub(crate) async fn shutdown(&self) {
        let deadline = Instant::now() + SHUTDOWN_MAX;
        let mut late = Vec::new();
        for mut handle in self.cancel_all() {
            if tokio::time::timeout_at(deadline, &mut handle)
                .await
                .is_err()
            {
                handle.abort();
                late.push(handle);
            }
        }
        // An aborted task lets go of what it holds (the host among it) once it is polled again.
        let ended = futures_util::future::join_all(late);
        let _in_time = tokio::time::timeout(SHUTDOWN_MAX, ended).await;
    }

    /// Reopens the registry after [Self::shutdown], for a supervisor that starts again.
    pub(crate) fn reopen(&self) {
        let mut registry = self.lock();
        registry.closed = false;
        registry.swept.clear();
    }

    /// An answer is about to take over this message: no clean-up may delete it. False when that could not be recorded.
    pub(crate) fn disown(&self, row: &Posted) -> bool {
        self.ledger.remove(row)
    }

    /// The answer was refused: the message is progress again.
    pub(crate) fn remember(&self, row: &Posted) {
        self.ledger.add(row, crate::unified_manager::now_ms());
    }

    /// A message no task answers for may still be in this channel.
    pub(crate) fn has_strays(
        &self,
        platform: &'static str,
        connection: &str,
        channel: &str,
    ) -> bool {
        let mut left = self
            .ledger
            .of(platform, connection, crate::unified_manager::now_ms());
        left.retain(|row| row.channel == channel);
        let registry = self.lock();
        left.iter().any(|row| !registry.owned.contains(row))
    }

    /// Deletes messages of a connection that no task answers for, once per connect. `target` builds the transport of a
    /// stored chat address.
    pub(crate) fn sweep(
        self: &Arc<Self>,
        platform: &'static str,
        connection: &str,
        now_ms: u64,
        target: impl Fn(&str) -> Arc<dyn LiveTransport> + Send + 'static,
    ) {
        {
            let mut registry = self.lock();
            if registry.closed || !registry.swept.insert((platform, connection.to_owned())) {
                return;
            }
        }
        let mut left = self.ledger.of(platform, connection, now_ms);
        left.retain(|row| !self.lock().owned.contains(row));
        if left.is_empty() {
            return;
        }
        let live = Arc::downgrade(self);
        self.spawn(async move {
            for attempt in 0..SWEEP_ATTEMPTS {
                if attempt > 0 {
                    tokio::time::sleep(SWEEP_RETRY).await;
                }
                let mut again = Vec::new();
                for row in left {
                    // An answer took it over since.
                    if live.upgrade().is_none_or(|live| !live.ledger.has(&row)) {
                        continue;
                    }
                    let handle = LiveHandle(row.message.clone());
                    let gone = target(&row.channel)
                        .edit_or_delete(&handle, LiveChange::Delete)
                        .await;
                    let Some(live) = live.upgrade().filter(|live| !live.lock().closed) else {
                        return;
                    };
                    if settled(&gone) {
                        live.ledger.remove(&row);
                    } else {
                        again.push(row);
                    }
                }
                if again.is_empty() {
                    return;
                }
                left = again;
            }
        });
    }

    async fn run(
        self: &Arc<Self>,
        follow: Follow,
        mut commands: mpsc::UnboundedReceiver<Command>,
        mut read: watch::Receiver<u64>,
    ) {
        let mut run = Run::new(follow, self.details);
        let mut events: Option<broadcast::Receiver<ThreadLive>> = None;
        let mut subscribed = !self.details;
        while !run.cancelled {
            if std::mem::take(&mut run.stale) {
                let at = *read.borrow_and_update();
                run.refresh(at).await;
            }
            run.write_text(events.is_some());
            match run.machine.next(Instant::now()) {
                Step::Finished => break,
                Step::Do(action) => {
                    let outcome = {
                        let call = self.perform(&run.follow, &action, run.machine.handle());
                        let mut call = pin!(call);
                        loop {
                            tokio::select! {
                                biased;
                                outcome = &mut call => break outcome,
                                Some(command) = commands.recv() => run.inbox.push(command),
                                signal = next_signal(&mut events, &mut run.projector) => {
                                    run.signals.push(signal);
                                }
                            }
                        }
                    };
                    run.after(&action, outcome);
                    if !std::mem::replace(&mut subscribed, true) {
                        events = tokio::time::timeout(
                            WATCH_MAX,
                            run.follow.source.watch(&run.follow.thread),
                        )
                        .await
                        .ok()
                        .flatten();
                        run.stale = true;
                    }
                }
                Step::WaitUntil(at) => {
                    let wake = at.min(Instant::now() + run.tick());
                    tokio::select! {
                        biased;
                        Some(command) = commands.recv() => run.command(command),
                        signal = next_signal(&mut events, &mut run.projector) => run.signal(signal),
                        Ok(()) = read.changed() => run.stale = true,
                        () = tokio::time::sleep_until(wake) => run.stale = true,
                    }
                }
            }
        }
        // A message this task could not remove is left to the next sweep.
        if let Some(handle) = run.machine.handle() {
            self.lock().owned.remove(&run.follow.row(handle));
        }
    }

    /// Makes one call and keeps the record of the message right.
    async fn perform(
        &self,
        follow: &Follow,
        action: &Action,
        handle: Option<&LiveHandle>,
    ) -> Outcome<Option<LiveHandle>> {
        let outcome = match (action, handle) {
            (Action::Typing, _) => {
                let call = follow.transport.send_typing();
                self.presence(follow, call).await.map(|()| None)
            }
            (Action::Status(text), _) => {
                let call = follow.transport.set_status(Some(text));
                self.presence(follow, call).await.map(|()| None)
            }
            (Action::ClearStatus, _) => limited(
                follow.transport.set_status(None),
                Outcome::RetryAfter(Duration::from_secs(1)),
            )
            .await
            .map(|()| None),
            (Action::Post(text), _) => {
                let posted =
                    limited(follow.transport.post_or_stream(text), Outcome::Ambiguous).await;
                if let Outcome::Done(handle) = &posted {
                    let row = follow.row(handle);
                    self.lock().owned.insert(row.clone());
                    self.ledger.add(&row, crate::unified_manager::now_ms());
                    // Checked after the record: an answer that comes later removes it itself.
                    if !follow.transport.shows_progress(handle) {
                        self.ledger.remove(&row);
                    }
                }
                posted.map(Some)
            }
            (_, None) => Outcome::Gone,
            (action, Some(handle)) => {
                let change = match action {
                    Action::Edit(text) => LiveChange::Edit(text.clone()),
                    Action::Close(text) => LiveChange::Close(text.clone()),
                    _ => LiveChange::Delete,
                };
                let last = !matches!(action, Action::Edit(_));
                let changed = limited(
                    follow.transport.edit_or_delete(handle, change),
                    Outcome::RetryAfter(Duration::from_secs(1)),
                )
                .await;
                if changed == Outcome::Gone || (last && settled(&changed)) {
                    let row = follow.row(handle);
                    self.ledger.remove(&row);
                    self.lock().owned.remove(&row);
                }
                changed.map(|()| None)
            }
        };
        if let (Action::Post(_) | Action::Edit(_), false) =
            (action, matches!(outcome, Outcome::Done(_)))
        {
            tracing::debug!(platform = follow.platform, connection = %follow.connection, ?outcome, "progress message not written");
        }
        outcome
    }

    /// Typing or a status, held back while the platform keeps rejecting the connection.
    async fn presence(&self, follow: &Follow, call: impl Future<Output = Outcome>) -> Outcome {
        let breaker = self
            .lock()
            .breakers
            .entry(follow.connection.clone())
            .or_default()
            .clone();
        let lock = || breaker.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(wait) = lock().hold(Instant::now()) {
            return Outcome::RetryAfter(wait);
        }
        let outcome = limited(call, Outcome::RetryAfter(Duration::from_secs(1))).await;
        let mut breaker = lock();
        let before = breaker.suspended();
        breaker.record(&outcome, Instant::now());
        if breaker.suspended() && !before {
            tracing::warn!(platform = follow.platform, connection = %follow.connection, "typing stopped: the platform keeps rejecting the bot token");
        }
        outcome
    }
}

/// The message needs no more clean-up.
fn settled(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Done(()) | Outcome::Gone | Outcome::Refused
    )
}

async fn limited<T>(call: impl Future<Output = Outcome<T>>, late: Outcome<T>) -> Outcome<T> {
    tokio::time::timeout(CALL_MAX, call).await.unwrap_or(late)
}

/// The next event that matters. Without a watch it never answers.
async fn next_signal(
    events: &mut Option<broadcast::Receiver<ThreadLive>>,
    projector: &mut Projector,
) -> Signal {
    use broadcast::error::RecvError;
    loop {
        let Some(rx) = events else {
            return std::future::pending().await;
        };
        match rx.recv().await {
            Ok(event) => match projector.apply(&event) {
                Signal::None => {}
                signal => return signal,
            },
            Err(RecvError::Lagged(_)) => {
                projector.resync();
                return Signal::RunEdge;
            }
            Err(RecvError::Closed) => {
                *events = None;
                return Signal::RunEdge;
            }
        }
    }
}

impl Follow {
    fn row(&self, handle: &LiveHandle) -> Posted {
        Posted {
            platform: self.platform,
            connection: self.connection.clone(),
            channel: self.channel.clone(),
            message: handle.0.clone(),
        }
    }
}

/// The state of one task.
struct Run {
    follow: Follow,
    machine: Machine,
    projector: Projector,
    started: Instant,
    details: bool,
    /// Ask the host again before the next decision.
    stale: bool,
    cancelled: bool,
    active: bool,
    /// What arrived while a call was in flight.
    inbox: Vec<Command>,
    signals: Vec<Signal>,
}

impl Run {
    fn new(follow: Follow, details: bool) -> Self {
        let started = Instant::now();
        let unconfirmed = render::closing(Closing::Unconfirmed, follow.lang).to_owned();
        let mut machine = Machine::new(follow.transport.cadence(), unconfirmed, started);
        if follow.transport.shows_status() {
            machine = machine.with_status(started);
        }
        Self {
            machine,
            follow,
            projector: Projector::default(),
            started,
            details,
            stale: true,
            cancelled: false,
            active: true,
            inbox: Vec::new(),
            signals: Vec::new(),
        }
    }

    fn tick(&self) -> Duration {
        Duration::from_millis(if self.machine.ending() {
            250
        } else if self.machine.seen_busy() {
            2000
        } else {
            500
        })
    }

    async fn refresh(&mut self, read: u64) {
        let (source, thread) = (&self.follow.source, &self.follow.thread);
        let busy = source.busy(thread).await;
        self.machine.outbox_read(read);
        if !busy {
            self.machine
                .set_reply(source.reply_state(thread, self.follow.since_ms));
        }
        self.machine.set_busy(busy, Instant::now());
        // A message on its way out keeps what it was: a retried delete is still the same delete.
        let active = !self.machine.ending() && (self.active || self.machine.following());
        if active != std::mem::replace(&mut self.active, active) {
            self.follow.transport.set_active(active);
        }
    }

    fn write_text(&mut self, watching: bool) {
        if !self.machine.following() {
            return;
        }
        let elapsed = self.started.elapsed();
        let (lang, detail) = (self.follow.lang, self.follow.detail);
        let shown = watching && self.follow.source.output_ok(&self.follow.thread);
        let mut view = if shown {
            self.projector.view()
        } else {
            TurnView::default()
        };
        let waiting = view.phase == Phase::Waiting;
        if waiting && self.follow.transport.asks_here() {
            view.phase = Phase::WaitingHere;
        }
        let text = if elapsed >= LIVE_MAX {
            render::still_running(lang).to_owned()
        } else {
            let elapsed = if self.details {
                elapsed
            } else {
                Duration::ZERO
            };
            render::render(&view, detail, lang, elapsed)
        };
        self.machine.set_planned(view.plan.len() > 1);
        self.machine.set_text(text, waiting, Instant::now());
    }

    fn after(&mut self, action: &Action, outcome: Outcome<Option<LiveHandle>>) {
        self.machine.done(action, outcome, Instant::now());
        for command in std::mem::take(&mut self.inbox) {
            self.command(command);
        }
        for signal in std::mem::take(&mut self.signals) {
            self.signal(signal);
        }
    }

    fn signal(&mut self, signal: Signal) {
        match signal {
            Signal::RunEdge => {
                // A run's answer comes after its finish line: an earlier position is another run's.
                self.machine.forget_answer();
                self.stale = true;
            }
            Signal::Answer(seq) => {
                self.machine.answered(seq);
                self.stale = true;
            }
            Signal::View | Signal::None => {}
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Supersede => self.machine.supersede(),
            Command::Hold => self.machine.hold(Instant::now()),
            Command::Release => {
                self.machine.release();
                self.stale = true;
            }
            Command::Close(kind) => {
                let text = render::closing(kind, self.follow.lang);
                self.machine.close(text.to_owned());
            }
            Command::Cancel => self.cancelled = true,
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
