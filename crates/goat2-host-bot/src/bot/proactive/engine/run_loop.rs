//! The background loop. Off or paused it opens nothing and waits for a settings change. On, it
//! sleeps until the next thing is due, with a 15-minute guard for a clock that jumped.

use super::super::harvester::{HarvestScope, seed_first_run};
use super::super::hub_copy::follow_settings;
use super::super::{channels, discovery};
use super::cycle::{self, Request};
use super::*;

const CLOCK_GUARD: Duration = Duration::from_secs(15 * 60);
const BUSY_RETRY: Duration = Duration::from_secs(60);
/// How long a message waits for the person's own conversation to end.
const BUSY_LIMIT_MS: i64 = 10 * 60 * 1000;

pub(crate) fn sweep_every_ms(settings: &ProactiveBotSettings) -> Option<i64> {
    let minutes = match settings.proactivity_level {
        ProactiveLevel::Balanced => 45,
        ProactiveLevel::Proactive => 15,
        ProactiveLevel::BriefingsOnly | ProactiveLevel::Off => return None,
    };
    settings
        .contextual_nudges_enabled
        .then_some(minutes * 60_000)
}

pub async fn run_background_loop(host: Host) {
    run_background_loop_with_clock(host, now_ms).await;
}

/// A model turn, a queued message or an open question in the main bot's chat.
pub(in crate::bot::proactive) fn main_busy(host: &Host, bot_id: &BotId) -> bool {
    host.bot(bot_id).is_some_and(|bot| {
        let thread = &bot.session_thread_id;
        host.runtime_of(thread)
            .is_some_and(|rt| rt.active_run.is_some())
            || host.store().fold(thread).is_some_and(|f| {
                f.active_run_id.is_some()
                    || !f.queued_inputs.is_empty()
                    || !f.open_requests.is_empty()
            })
    })
}

struct Loop<'a> {
    host: &'a Host,
    /// When a due message first found the chat busy.
    busy_since: Option<i64>,
    pending_nudge_at: Option<tokio::time::Instant>,
    next_sweep_at: Option<i64>,
    next_stewardship_at: Option<i64>,
    /// Backoff for a slot that failed without finishing, so it never spins.
    slot_backoff: Option<(String, tokio::time::Instant, u32)>,
    missed_logged: HashSet<String>,
    /// The briefing's time and days on the last pass; empty while turned off.
    schedule: Option<(String, Vec<u8>)>,
    first_channels: discovery::Step,
    ready: bool,
}

impl Loop<'_> {
    fn park(&mut self) {
        self.busy_since = None;
        self.pending_nudge_at = None;
        self.next_sweep_at = None;
        self.next_stewardship_at = None;
        self.slot_backoff = None;
    }

    /// None: wait, the chat is busy. Some(card_only): go.
    fn turn(&mut self, bot_id: &BotId, now: i64) -> Option<bool> {
        if !main_busy(self.host, bot_id) {
            self.busy_since = None;
            return Some(false);
        }
        let since = *self.busy_since.get_or_insert(now);
        if now - since < BUSY_LIMIT_MS {
            return None;
        }
        self.busy_since = None;
        Some(true)
    }

    /// The first pass on this start: storage upkeep, the first-run baseline and anything a stopped
    /// host left unfinished.
    async fn prepare(
        &mut self,
        store: &ProactiveStore,
        id: &BotId,
        settings: &ProactiveBotSettings,
        now: i64,
    ) {
        let upkeep = store.clone();
        match tokio::task::spawn_blocking(move || upkeep.maintain_storage()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::debug!(%error, "proactive store upkeep deferred"),
            Err(error) => tracing::debug!(%error, "proactive store upkeep did not run"),
        }
        if authorize_main(self.host).await.is_err() {
            return;
        }
        let Ok(_ticket) = goat2_host_core::bot::runtime::BotWrite::admit(self.host) else {
            return;
        };
        let _guard = self.host.bot_services().proactive.run_lock.lock().await;
        let prepared = seed_first_run(self.host, store, settings, now).and_then(|first| {
            // Turned on inside today's catch-up window: the first briefing is the next one.
            if first
                && let Some(slot) =
                    next_morning_briefing_slot(settings, id.as_str(), now, |_| false)
                && slot.late_catch_up
            {
                store.record_completed_firing(
                    &slot.firing_id,
                    ProactiveAuditOutcome::NothingToDo,
                    now,
                )?;
            }
            for draft in store.recover_inflight_drafts_on_startup()? {
                let _ = reconcile_slack_draft(self.host, store, &draft.draft.id);
            }
            cycle::recover_pending(self.host, store, id, now)
        });
        match prepared {
            Ok(()) => {
                self.ready = true;
                publish_status_change(self.host, store);
            }
            Err(error) => tracing::warn!(%error, "proactive start not finished; tried again"),
        }
    }

    /// A briefing turned on, or moved to a time that has passed today, starts with the next one:
    /// nobody who says "make it 9" at 10 wants one at once. A slot missed while the machine slept is still caught up.
    fn follow_schedule(
        &mut self,
        store: &ProactiveStore,
        id: &BotId,
        settings: &ProactiveBotSettings,
        now: i64,
    ) {
        let schedule = (
            settings.morning_briefing_time.clone(),
            settings.morning_briefing_weekdays.clone(),
        );
        let before = self.schedule.replace(schedule);
        if before.is_none() || before == self.schedule {
            return;
        }
        let fired = |_: &str| false;
        let passed = missed_today_beyond_grace_firing_id(settings, id.as_str(), now, fired)
            .or_else(|| {
                next_morning_briefing_slot(settings, id.as_str(), now, fired)
                    .filter(|slot| slot.late_catch_up)
                    .map(|slot| slot.firing_id)
            });
        if let Some(passed) = passed {
            let outcome = ProactiveAuditOutcome::NothingToDo;
            let _ = store.record_completed_firing(&passed, outcome, now);
        }
    }

    async fn log_missed(
        &mut self,
        store: &ProactiveStore,
        id: &BotId,
        settings: &ProactiveBotSettings,
        now: i64,
    ) {
        let bot_id = id.as_str();
        let missed = missed_today_beyond_grace_firing_id(settings, bot_id, now, |fid| {
            store.has_firing_id(fid).unwrap_or(false)
        });
        if let Some(missed) = missed
            && !self.missed_logged.contains(&missed)
            && authorize_main(self.host)
                .await
                .is_ok_and(|(current, _)| current == *id)
            && self.missed_logged.insert(missed.clone())
        {
            let outcome = ProactiveAuditOutcome::MissedBeyondGrace;
            let _ = store.record_completed_firing(&missed, outcome, now);
            let _ = store.record_audit(
                bot_id,
                ProactiveBriefingKind::MorningBriefing,
                ProactiveTriggerKind::Schedule,
                outcome,
                0,
                &[],
                "Missed scheduled Morning Briefing beyond 2h catch-up grace; skipped without burst.",
                now,
            );
        }
    }
}

pub(in crate::bot::proactive) async fn run_background_loop_with_clock(
    host: Host,
    now_ms: impl Fn() -> i64 + Copy,
) {
    let state = &host.bot_services().proactive;
    let (wake, shutdown) = (state.wake.clone(), state.shutdown.clone());
    let mut settings_rx = host.settings_store().watch();
    let mut cards_rx = host.subscribe_card_updates();
    let mut unanswered = super::super::unanswered::Deadlines::default();
    let mut rebuild_deadlines = true;
    let mut lp = Loop {
        host: &host,
        busy_since: None,
        pending_nudge_at: None,
        next_sweep_at: None,
        next_stewardship_at: None,
        slot_backoff: None,
        missed_logged: HashSet::new(),
        schedule: None,
        first_channels: Default::default(),
        ready: false,
    };

    // The activity log compares with this; what changed while the host was stopped is not known.
    channels::log_changes(&host, None);
    // What the Hub's copy already holds; only a change from here on needs a new one.
    state.note_copied(&settings_rx.borrow().proactive_bot.clone());
    while !shutdown.load(Ordering::Acquire) {
        // Only changed() marks a version seen. A card winning select at the same time as an
        // unmute must not consume the settings wake and lose the rebuild.
        let settings = settings_rx.borrow().proactive_bot.clone();
        let now = now_ms();

        if !settings.enabled || settings.proactivity_level == ProactiveLevel::Off || settings.paused
        {
            lp.park();
            if !settings.enabled || settings.proactivity_level == ProactiveLevel::Off {
                lp.schedule = Some(Default::default());
            }
            rebuild_deadlines = true;
            tokio::select! {
                _ = wake.notified() => {}
                res = settings_rx.changed() => {
                    if res.is_err() { break; }
                    follow_settings(&host, &settings_rx.borrow().proactive_bot.clone());
                    channels::log_changes(&host, None);
                    // Only a store some client already opened has a status to correct.
                    if let Some(store) = state.opened() {
                        publish_status_change(&host, &store);
                    }
                }
            }
            continue;
        }

        let ready = match main_target(&host) {
            Ok((id, _)) => state.store(&host).map(|store| (id, store)),
            Err(why) => Err(why),
        };
        let Ok((id, store)) = ready else {
            lp.park();
            rebuild_deadlines = true;
            tokio::select! {
                _ = wake.notified() => {}
                _ = tokio::time::sleep(BUSY_RETRY) => {}
                res = settings_rx.changed() => if res.is_err() { break; }
            }
            continue;
        };
        if !lp.ready {
            lp.prepare(&store, &id, &settings, now).await;
        }
        let bot_id = id.as_str();
        // Rebuilt on activation, resume, settings changes and missed card events. While armed only
        // changed threads and due pages need a fold read.
        let next_request = if super::super::unanswered::enabled(&settings, now) {
            if rebuild_deadlines {
                unanswered.set_floor(store.baseline_ms().ok().flatten().unwrap_or(now));
                unanswered.reset(&host, now);
                rebuild_deadlines = false;
            }
            unanswered.tick(&host, &store, now_ms).await
        } else {
            rebuild_deadlines = true;
            None
        };
        lp.follow_schedule(&store, &id, &settings, now);
        lp.log_missed(&store, &id, &settings, now).await;

        let paused = settings.is_paused_at(now);
        if paused {
            lp.park();
        }
        let quiet = is_quiet_hours_now(&host.settings_store().get().notifications, now);
        if lp.ready && !paused && !quiet && !main_busy(&host, &id) {
            discovery::step(&host, &store, &mut lp.first_channels, now).await;
        }
        if lp.ready && !paused {
            if let Ok(cfg) = store.get_stewardship_config()
                && cfg.enabled
            {
                let due_at = lp.next_stewardship_at.get_or_insert(now);
                if *due_at <= now {
                    if let Err(error) =
                        super::super::stewardship::run_stewardship_sweep_at(&host, &store, now)
                    {
                        tracing::debug!(%error, "stewardship sweep skipped");
                    }
                    lp.next_stewardship_at = Some(now.saturating_add(cfg.sweep_interval_ms));
                }
            } else {
                lp.next_stewardship_at = None;
            }
        }
        let mut waits_for_chat = false;

        // The morning briefing.
        let slot = (!paused)
            .then(|| {
                next_morning_briefing_slot(&settings, bot_id, now, |fid| {
                    store.has_firing_id(fid).unwrap_or(false)
                        || store.briefed_on_day_of(fid).unwrap_or(false)
                })
            })
            .flatten();
        let backoff = lp.slot_backoff.as_ref().and_then(|(fid, until, _)| {
            let left = until.saturating_duration_since(tokio::time::Instant::now());
            (slot.as_ref().is_some_and(|s| s.firing_id == *fid) && !left.is_zero()).then_some(left)
        });
        if let Some(due) = slot.as_ref().filter(|s| s.due_at_ms <= now)
            && backoff.is_none()
        {
            if let Some(card_only) = lp.turn(&id, now) {
                let request = Request {
                    kind: ProactiveBriefingKind::MorningBriefing,
                    trigger: ProactiveTriggerKind::Schedule,
                    firing_id: due.firing_id.clone(),
                    scope: HarvestScope::AllEnabled,
                    late_catch_up: due.late_catch_up,
                    force_include_recent: false,
                    card_only,
                };
                let res = cycle::run(&host, &store, request, now_ms()).await;
                // Every other outcome closed the slot, or the settings that held it back changed.
                let failed = !store.has_firing_id(&due.firing_id).unwrap_or(false);
                if failed {
                    if let Err(error) = &res {
                        tracing::debug!(%error, "scheduled briefing will be tried again");
                    }
                    let tries = lp
                        .slot_backoff
                        .as_ref()
                        .filter(|(fid, _, _)| *fid == due.firing_id)
                        .map_or(0, |(_, _, n)| *n);
                    lp.slot_backoff = Some((
                        due.firing_id.clone(),
                        tokio::time::Instant::now() + scheduled_retry_backoff(tries),
                        tries.saturating_add(1),
                    ));
                } else {
                    lp.slot_backoff = None;
                }
                continue;
            }
            waits_for_chat = true;
        }

        // An event, or the regular check of every source, outside quiet hours only.
        let sweep = sweep_every_ms(&settings).filter(|_| !paused);
        match sweep {
            None => lp.next_sweep_at = None,
            // A lower level or a faster one takes effect now, not after the old wait.
            Some(every) => {
                let at = lp
                    .next_sweep_at
                    .map_or(now + every, |at| at.min(now + every));
                lp.next_sweep_at = Some(at);
            }
        }
        let sweep_due = !quiet && lp.next_sweep_at.is_some_and(|at| at <= now);
        let event_due = lp
            .pending_nudge_at
            .is_some_and(|at| at <= tokio::time::Instant::now());
        if event_due && quiet {
            // Still unread at its source: the next briefing or sweep picks it up.
            lp.pending_nudge_at = None;
        } else if (sweep_due || event_due) && !waits_for_chat {
            if let Some(card_only) = lp.turn(&id, now) {
                lp.pending_nudge_at = None;
                let request = if sweep_due {
                    let every = sweep.unwrap_or(1);
                    lp.next_sweep_at = Some(now + every);
                    Request {
                        kind: ProactiveBriefingKind::ContextualNudge,
                        trigger: ProactiveTriggerKind::Schedule,
                        firing_id: format!("sweep:{bot_id}:{now}"),
                        scope: HarvestScope::AllEnabled,
                        late_catch_up: false,
                        force_include_recent: false,
                        card_only,
                    }
                } else {
                    Request {
                        kind: ProactiveBriefingKind::ContextualNudge,
                        trigger: ProactiveTriggerKind::Event,
                        firing_id: format!("event:{bot_id}:{now}"),
                        scope: HarvestScope::ThreadsOnly,
                        late_catch_up: false,
                        force_include_recent: false,
                        card_only,
                    }
                };
                if let Err(error) = cycle::run(&host, &store, request, now_ms()).await {
                    tracing::debug!(%error, "proactive check not finished");
                }
                continue;
            }
            waits_for_chat = true;
        }

        let until = |at: i64| Duration::from_millis(at.saturating_sub(now_ms()).max(100) as u64);
        let mut sleep = CLOCK_GUARD;
        if waits_for_chat || !lp.ready {
            sleep = sleep.min(BUSY_RETRY);
        } else {
            if let Some(left) = backoff {
                sleep = sleep.min(left);
            } else if let Some(slot) = &slot {
                sleep = sleep.min(until(slot.due_at_ms));
            }
            if let Some(at) = lp.next_sweep_at.filter(|_| !quiet) {
                sleep = sleep.min(until(at));
            }
            if let Some(at) = lp.pending_nudge_at {
                sleep = sleep.min(at.saturating_duration_since(tokio::time::Instant::now()));
            }
        }
        if let Some(at) = settings.paused_until_ms.filter(|at| *at > now) {
            sleep = sleep.min(until(at));
        }
        if let Some(at) = next_request {
            sleep = sleep.min(until(at));
        }
        if let Some(at) = lp.next_stewardship_at {
            sleep = sleep.min(until(at));
        }

        tokio::select! {
            _ = wake.notified() => { rebuild_deadlines = true; }
            res = settings_rx.changed() => {
                if res.is_err() { break; }
                rebuild_deadlines = true;
                follow_settings(&host, &settings_rx.borrow().proactive_bot.clone());
                channels::log_changes(&host, None);
                publish_status_change(&host, &store);
            }
            card = cards_rx.recv() => {
                if !rebuild_deadlines {
                    match &card {
                        Ok(CardUpdate::Removed { thread_id, .. }) => unanswered.remove(thread_id),
                        Ok(CardUpdate::Reset(_)) | Err(_) => rebuild_deadlines = true,
                        Ok(update) => {
                            for card in update.cards() {
                                unanswered.changed(card, now_ms());
                            }
                        }
                    }
                }
                if let Ok(CardUpdate::Changed(card)) = card
                    && sweep.is_some()
                    && settings.sources.threads_enabled
                    && card.kind != goat2_contracts::ThreadKind::Bot
                    && (card.needs_you.is_some()
                        || card.status == goat2_contracts::ThreadStatus::Failed)
                    && lp.pending_nudge_at.is_none()
                {
                    lp.pending_nudge_at = Some(tokio::time::Instant::now() + EVENT_COALESCE_WINDOW);
                }
            }
            _ = tokio::time::sleep(sleep) => {}
        }
    }
}
