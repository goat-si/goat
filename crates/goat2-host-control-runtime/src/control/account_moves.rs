//! Moves threads to another account of their provider (goat-si/goat#7245): when a person changes the default account,
//! and when a thread stops at a usage limit while another account is ready. goat2-host-engines decides which threads
//! and which account (providers::account_moves). Everything here goes through the thread's actor.
//!
//! A host that stops while it moves a thread leaves one that goes on by itself or is found here at the next start:
//! see the actor's account_move.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, Fold, ModelSelection, RequestKind, RequestOpened, RunId,
    RunningSessionSwitchPolicy, ThreadCard, ThreadId,
};
use goat2_host_core::bot::model_policy::explicit_pick;
use goat2_host_core::bot::registry::bot_of_thread;
use goat2_host_ports::core::account_move::LimitTrail;
use goat2_host_ports::core::usage_limit::{active_usage_limit_request, parse_usage_limit_run_id};
use goat2_host_ports::thread_rules::parse_ms;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinSet;

use crate::api::{CardUpdate, WsHost};
use crate::core::actor::Msg;
use crate::core::commands::{ask, provider_switch};
use crate::core::{Host, WeakHost};
use crate::providers::account_moves::{
    AccountMove, default_account, has_work, stopped_at_limit, waits_at_limit,
};

/// Threads moved at the same time. Each one stops an engine session and starts another.
const AT_ONCE: usize = 4;
/// How often waiting threads are looked at again: a limit may have ended or an account may be ready.
const LOOK_AGAIN: Duration = Duration::from_secs(30);
/// How long the accounts a thread already tried are remembered before its log is read again.
const TRIED_FOR: Duration = Duration::from_secs(5 * 60);
/// How long an account that could not be checked is left alone.
const CHECK_AGAIN: Duration = Duration::from_secs(10 * 60);
/// A thread goes on by itself only this long after its limit. One left for longer waits for a person, so an update
/// or a new account does not start work that nobody expects any more.
const FAILOVER_FOR_MS: i64 = 24 * 60 * 60 * 1000;

/// What a thread waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Goal {
    /// A person moves it to this account.
    Move {
        driver: String,
        to: String,
        follows_default: bool,
    },
    /// It stopped at a limit: any account that can take over.
    Failover,
}

/// What the log of a stopped thread says about its limits.
#[derive(Debug, Clone)]
struct Tried {
    request: goat2_contracts::RequestId,
    trail: LimitTrail,
    read: Instant,
}

#[derive(Debug, Default)]
struct Outcome {
    /// Look again at the next change or after [LOOK_AGAIN].
    wait: bool,
    /// The thread goes on with another account.
    moved: bool,
    tried: Option<Tried>,
    unchecked: Vec<String>,
}

impl Outcome {
    fn done() -> Self {
        Self::default()
    }

    fn moved() -> Self {
        Self {
            moved: true,
            ..Self::default()
        }
    }

    fn wait() -> Self {
        Self {
            wait: true,
            ..Self::default()
        }
    }
}

/// Starts the runner. Called once, after the host settled the runs of its last process.
pub fn start(host: &Host) {
    let (tx, moves) = mpsc::unbounded_channel();
    host.providers_service().set_account_moves(tx);
    // Subscribed before the cards are read: no change falls between the two.
    let cards = host.cards_tx().subscribe();
    let runner = Runner::new(host);
    let weak = host.downgrade();
    let task = tokio::spawn(async move {
        runner.run(moves, cards).await;
        // Whoever waits for a decision hears that there is none.
        if let Some(host) = weak.upgrade() {
            host.providers_service().end_failovers();
        }
    });
    host.track(&task);
}

struct Runner {
    host: WeakHost,
    goals: HashMap<ThreadId, Goal>,
    due: VecDeque<ThreadId>,
    busy: HashSet<ThreadId>,
    tried: HashMap<ThreadId, Tried>,
    checked: HashMap<String, Instant>,
    jobs: JoinSet<(ThreadId, Goal, Outcome)>,
}

impl Runner {
    fn new(host: &Host) -> Self {
        let mut runner = Self {
            host: host.downgrade(),
            goals: HashMap::new(),
            due: VecDeque::new(),
            busy: HashSet::new(),
            tried: HashMap::new(),
            checked: HashMap::new(),
            jobs: JoinSet::new(),
        };
        runner.seed(host);
        runner
    }

    /// Every stopped thread is looked at once: also one whose move a restart cut off.
    fn seed(&mut self, host: &Host) {
        for card in host.store().cards() {
            self.card_changed(&card);
        }
    }

    async fn run(
        mut self,
        mut moves: mpsc::UnboundedReceiver<AccountMove>,
        mut cards: broadcast::Receiver<CardUpdate>,
    ) {
        let Some(mut settings) = self.host.upgrade().map(|h| h.settings_store().watch()) else {
            return;
        };
        let mut tick = tokio::time::interval(LOOK_AGAIN);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            if !self.start_jobs() {
                return;
            }
            tokio::select! {
                next = moves.recv() => match next {
                    Some(next) => self.move_asked(next),
                    None => return,
                },
                update = cards.recv() => match update {
                    Ok(CardUpdate::Changed(card)) => self.card_changed(&card),
                    Ok(CardUpdate::Removed { thread_id, .. }) => self.forget(&thread_id),
                    Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        let Some(host) = self.host.upgrade() else { return };
                        self.seed(&host);
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Closed) => return,
                },
                changed = settings.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    self.all_due();
                }
                _ = tick.tick(), if !self.goals.is_empty() => self.all_due(),
                Some(ended) = self.jobs.join_next(), if !self.jobs.is_empty() => match ended {
                    Ok((thread, goal, outcome)) => self.ended(thread, &goal, outcome),
                    Err(error) => {
                        // A panic names no thread. Every goal is still there, so all are looked at again.
                        tracing::error!(%error, "moving a thread to another account failed");
                        self.busy.clear();
                    }
                },
            }
        }
    }

    fn all_due(&mut self) {
        self.due = self.goals.keys().cloned().collect();
    }

    fn make_due(&mut self, thread: &ThreadId) {
        if !self.due.contains(thread) {
            self.due.push_back(thread.clone());
        }
    }

    fn forget(&mut self, thread: &ThreadId) {
        self.goals.remove(thread);
        self.tried.remove(thread);
    }

    fn move_asked(&mut self, asked: AccountMove) {
        tracing::info!(to = %asked.to, threads = asked.threads.len(), "threads move to another account");
        for thread in asked.threads {
            self.goals.insert(
                thread.clone(),
                Goal::Move {
                    driver: asked.driver.clone(),
                    to: asked.to.clone(),
                    follows_default: asked.follows_default,
                },
            );
            self.make_due(&thread);
        }
    }

    fn card_changed(&mut self, card: &ThreadCard) {
        if !self.goals.contains_key(&card.id) {
            if !waits_at_limit(card) {
                return;
            }
            self.goals.insert(card.id.clone(), Goal::Failover);
        }
        self.make_due(&card.id);
    }

    /// Starts what is due, a few at a time. False once the host is gone or stopping.
    fn start_jobs(&mut self) -> bool {
        let Some(host) = self.host.upgrade().filter(|h| !h.is_shutting_down()) else {
            return false;
        };
        let mut later = VecDeque::new();
        while self.jobs.len() < AT_ONCE {
            let Some(thread) = self.due.pop_front() else {
                break;
            };
            let Some(goal) = self.goals.get(&thread).cloned() else {
                continue;
            };
            if !self.busy.insert(thread.clone()) {
                later.push_back(thread);
                continue;
            }
            let tried = self.tried.get(&thread).cloned();
            let host = host.clone();
            self.jobs.spawn(async move {
                let outcome = match &goal {
                    Goal::Move { .. } => move_thread(&host, &thread, &goal).await,
                    Goal::Failover => fail_over(&host, &thread, tried).await,
                };
                (thread, goal, outcome)
            });
        }
        self.due.append(&mut later);
        true
    }

    fn ended(&mut self, thread: ThreadId, goal: &Goal, outcome: Outcome) {
        self.busy.remove(&thread);
        if let Some(tried) = outcome.tried {
            self.tried.insert(thread.clone(), tried);
        }
        let Some(host) = self.host.upgrade() else {
            return;
        };
        for account in outcome.unchecked {
            self.check(&host, account);
        }
        if !outcome.moved {
            // Whoever waits for this thread hears now that it stopped.
            host.send_if_live(&thread, Msg::TellUntold);
        }
        if outcome.wait || self.goals.get(&thread) != Some(goal) {
            return;
        }
        self.forget(&thread);
        let Some(card) = host.store().card(&thread) else {
            return;
        };
        if let Goal::Move {
            driver,
            to,
            follows_default: true,
        } = goal
            && outcome.moved
        {
            // The default changed again while the thread moved: it follows.
            let settings = host.settings_store().get();
            let default = default_account(&settings, driver);
            if default != to && has_work(&card) {
                self.goals.insert(
                    thread.clone(),
                    Goal::Move {
                        driver: driver.clone(),
                        to: default.to_owned(),
                        follows_default: true,
                    },
                );
                self.make_due(&thread);
                return;
            }
        }
        // A thread that is at a limit now can still go on with another account: its move could not happen, or it
        // reached the next limit before this job was settled.
        self.card_changed(&card);
    }

    /// Checks an account nobody looked at since the host started, so that it can take over.
    fn check(&mut self, host: &Host, account: String) {
        let now = Instant::now();
        let recent = |at: &Instant| now.duration_since(*at) < CHECK_AGAIN;
        if self.checked.get(&account).is_some_and(recent) {
            return;
        }
        self.checked.insert(account.clone(), now);
        let checking = host.clone();
        let task = tokio::spawn(async move {
            let checked = checking
                .providers_service()
                .refresh(&checking, Some(&account))
                .await;
            if let Err(error) = checked {
                tracing::debug!(?error, "an account was not checked");
            }
        });
        host.track(&task);
    }
}

/// What a thread is and does now, or None when there is nothing to move.
struct Now {
    card: ThreadCard,
    fold: Fold,
}

impl Now {
    fn of(host: &Host, thread: &ThreadId) -> Option<Self> {
        let card = host.store().card(thread)?;
        let fold = host.store().fold(thread)?;
        has_work(&card).then_some(Self { card, fold })
    }

    fn account(&self) -> &str {
        self.card.engine.provider_instance_id.as_str()
    }

    fn model(&self) -> &str {
        &self.card.engine.model_selection.model
    }

    fn limit(&self) -> Option<&RequestOpened> {
        active_usage_limit_request(&self.fold.open_requests)
    }

    /// A person has to answer first, or the agent has not taken a message yet.
    fn unsettled(&self) -> bool {
        let asks = |r: &RequestOpened| r.kind != RequestKind::UsageLimit;
        self.fold.open_requests.iter().any(asks)
            || !self.fold.held_inputs.is_empty()
            || !self.fold.pending_steers.is_empty()
            || !self.fold.steered_inputs.is_empty()
    }
}

/// The person moves the thread, itself or with the default account.
async fn move_thread(host: &Host, thread: &ThreadId, goal: &Goal) -> Outcome {
    let Goal::Move {
        driver,
        to,
        follows_default,
    } = goal
    else {
        return Outcome::done();
    };
    let Some(now) = Now::of(host, thread) else {
        // Nothing is read of a thread whose log could not be written. It comes back by itself and moves then.
        let unread = host.store().card(thread).is_none()
            && !(host.store().cards_where(&mut |c| &c.id == thread)).is_empty();
        return if unread {
            Outcome::wait()
        } else {
            Outcome::done()
        };
    };
    if *follows_default {
        let settings = host.settings_store().get();
        let policy = settings.effective_running_session_switch_policy();
        if policy != RunningSessionSwitchPolicy::Restart || default_account(&settings, driver) != to
        {
            return Outcome::done();
        }
    }
    if now.account() == to {
        return Outcome::done();
    }
    if !host
        .providers_service()
        .can_take_over(to, Some(now.model()))
    {
        tracing::info!(%thread, %to, "the thread stays: the account cannot take it now");
        return Outcome::done();
    }
    if now.unsettled() {
        return Outcome::wait();
    }
    if stopped_at_limit(&now.card) {
        // The person pressed Stop: it goes on when they say so.
        if host.is_queue_held(thread) {
            return Outcome::done();
        }
        let mut outcome = move_stopped(host, thread, &now, to).await;
        // This account cannot take it, so another one may.
        outcome.wait = outcome.wait && selection_on(host, &now, to).is_some();
        return outcome;
    }
    move_running(host, thread, &now, to).await
}

/// The thread stopped at a limit: it goes on with an account that is ready, when the person lets it.
async fn fail_over(host: &Host, thread: &ThreadId, tried: Option<Tried>) -> Outcome {
    let Some(now) = Now::of(host, thread).filter(|now| stopped_at_limit(&now.card)) else {
        return Outcome::done();
    };
    let Some(limit) = now.limit().cloned() else {
        return Outcome::done();
    };
    if now.unsettled() || host.is_queue_held(thread) {
        return Outcome::wait();
    }
    let settings = host.settings_store().get();
    let old = limit
        .opened_at
        .as_deref()
        .and_then(parse_ms)
        .is_none_or(|at| goat2_engine_api::now_ms().saturating_sub(at) > FAILOVER_FOR_MS);
    let may =
        !old && host.providers_service().auto_switch_allowed_for_instance(
            now.account(),
            crate::providers::auto_switch_policy::AutoSwitchScope::InteractiveChat,
        ) && settings.effective_running_session_switch_policy()
            == RunningSessionSwitchPolicy::Restart;
    // The log is read again only for a thread that may go on.
    let known = tried.filter(|tried| {
        tried.request == limit.request_id && (!may || tried.read.elapsed() < TRIED_FOR)
    });
    let tried = match known {
        Some(tried) => tried,
        None => {
            let (store, id, account) = (
                host.store().clone(),
                thread.clone(),
                now.account().to_owned(),
            );
            let read = tokio::task::spawn_blocking(move || {
                let lines = store.read_after(&id, 0).ok()?;
                let at = goat2_engine_api::now_ms();
                Some(LimitTrail::read(&lines, &account, at))
            });
            let Ok(Some(trail)) = read.await else {
                return Outcome::wait();
            };
            Tried {
                request: limit.request_id.clone(),
                trail,
                read: Instant::now(),
            }
        }
    };
    if tried
        .trail
        .latest
        .as_deref()
        .is_some_and(|at| at != now.account())
    {
        // An earlier move got as far as the switch: the thread is on its new account and only has to go on.
        return move_to(host, thread, now.card.engine.model_selection.clone()).await;
    }
    let mut found = Default::default();
    if may {
        let mut left_out = tried.trail.at_limit.clone();
        loop {
            found = host
                .providers_service()
                .resolve_failover_with_usage_probe(
                    host,
                    now.account(),
                    Some(now.model()),
                    &left_out,
                    crate::providers::auto_switch_policy::AutoSwitchScope::InteractiveChat,
                )
                .await;
            match &found.account {
                // Nobody chose this account, so the thread must not lose its Vault fence there.
                Some(to) if !host.may_move_alone(thread, to).await => {
                    tracing::info!(%thread, %to, "left out: its sessions run without the Vault fence");
                    if !left_out.insert(to.clone()) {
                        found = Default::default();
                        break;
                    }
                }
                _ => break,
            }
        }
    }
    let mut outcome = match &found.account {
        Some(to) => {
            tracing::info!(%thread, from = %now.account(), %to, "the thread reached its limit and goes on with another account");
            move_stopped(host, thread, &now, to).await
        }
        None => Outcome::wait(),
    };
    outcome.tried = Some(tried);
    outcome.unchecked = found.unchecked;
    outcome
}

/// The thread's model on another account, when this host can hand the thread over to it.
fn selection_on(host: &Host, now: &Now, to: &str) -> Option<ModelSelection> {
    let wanted = ModelSelection {
        instance_id: to.into(),
        ..now.card.engine.model_selection.clone()
    };
    let selection = match explicit_pick(host, &wanted, true) {
        Ok(selection) => selection,
        Err(why) => {
            tracing::info!(thread = %now.card.id, %to, ?why, "the thread stays: its model does not run there");
            return None;
        }
    };
    match provider_switch(host, &now.card.id, &selection) {
        Ok(true) => Some(selection),
        Ok(false) => {
            tracing::info!(thread = %now.card.id, %to, "the thread stays: its provider takes no handoff");
            None
        }
        Err(why) => {
            tracing::info!(thread = %now.card.id, %to, why = %why.message, "the thread stays");
            None
        }
    }
}

/// Moves the thread and lets it go on, in one step of its actor.
async fn move_to(host: &Host, thread: &ThreadId, selection: ModelSelection) -> Outcome {
    let to = selection.instance_id.clone();
    match ask(host, thread, |reply| Msg::MoveAccount(selection, reply)).await {
        Ok(()) => Outcome::moved(),
        Err(why) => {
            tracing::info!(%thread, %to, why = %why.message, "the thread was not moved yet");
            Outcome::wait()
        }
    }
}

/// A bot's chat moves like its model picker moves it: at once while it is idle, else after its turn.
async fn switch_bot(host: &Host, thread: &ThreadId, selection: ModelSelection) -> bool {
    let frame = ClientFrame::ChangeThread {
        req_id: "account-move".to_owned(),
        client_request_id: format!("account-move:{}", crate::util::new_id("bot")),
        thread_id: thread.clone(),
        machine: None,
        model_selection: Some(selection),
        runtime_mode: None,
        interaction_mode: None,
        follow_up_mode: None,
    };
    match WsHost::command(host, frame).await {
        Ok(_) => true,
        Err(error) => {
            tracing::info!(%thread, why = %error.message, "the bot stays on its account");
            false
        }
    }
}

/// A bot chat stopped at a limit: the switch closes the limit, so its messages are sent again by the run's id.
async fn move_stopped_bot(
    host: &Host,
    thread: &ThreadId,
    selection: ModelSelection,
    run: Option<RunId>,
) -> Outcome {
    if !switch_bot(host, thread, selection).await {
        return Outcome::wait();
    }
    let retried = ask(host, thread, |reply| {
        Msg::RetryPreparation(false, run, reply)
    })
    .await;
    if let Err(why) = retried {
        tracing::warn!(%thread, why = %why.message, "the bot moved but its last message was not sent again");
    }
    host.send(thread, Msg::TellUntold);
    Outcome::moved()
}

/// Moves a thread stopped at a limit.
async fn move_stopped(host: &Host, thread: &ThreadId, now: &Now, to: &str) -> Outcome {
    let Some(selection) = selection_on(host, now, to) else {
        return Outcome::wait();
    };
    if bot_of_thread(host, thread).is_some() {
        let run = now
            .limit()
            .and_then(|limit| parse_usage_limit_run_id(&limit.request_id));
        return move_stopped_bot(host, thread, selection, run).await;
    }
    move_to(host, thread, selection).await
}

/// Moves a thread whose turn runs or waits to start.
async fn move_running(host: &Host, thread: &ThreadId, now: &Now, to: &str) -> Outcome {
    let Some(selection) = selection_on(host, now, to) else {
        return Outcome::done();
    };
    if let Some(bot) = bot_of_thread(host, thread) {
        // Its main chat finishes the turn first and then moves. Another tab of the bot stays.
        if bot.session_thread_id == *thread {
            switch_bot(host, thread, selection).await;
        }
        return Outcome::done();
    }
    move_to(host, thread, selection).await
}
