//! One proactive cycle in two short locked phases with the model call between them:
//! 1. gates, harvest and commit;
//! 2. the person's settings again, the claim, the settings once more, then the saved briefing and
//!    its chat message.
//!
//! No lock and no write ticket is held while a model writes, so snoozing, a Hub freeze and the
//! person's own chat never wait for it, and a stop made meanwhile drops the message.

use super::super::checkpoint::unclaim_cause;
use super::super::harvester::{HarvestScope, harvest_sources};
use super::super::store::{Delivered, Delivery};
use super::super::synthesis::{self, Written};
use super::super::web_watch;
use super::*;
use goat2_contracts::{
    BotProfile, HostSettings, LogEvent, NotificationSource, NotifyKind, ProactiveDeliveryMode,
    UserNotified,
};

pub type CycleResult = (ProactiveAuditOutcome, Option<ProactiveBriefing>, String);

pub struct Request {
    pub kind: ProactiveBriefingKind,
    pub trigger: ProactiveTriggerKind,
    pub firing_id: String,
    pub scope: HarvestScope,
    pub late_catch_up: bool,
    pub force_include_recent: bool,
    /// The main bot stayed busy for as long as a message may wait: only the card is surfaced.
    pub card_only: bool,
}

struct Gathered {
    bot_id: String,
    items: Vec<ProactiveBriefingItem>,
    sources_scanned: Vec<String>,
    incomplete_sources: Vec<String>,
    day_key: String,
    budget_left: u32,
}

struct Cycle<'a> {
    host: &'a Host,
    store: &'a ProactiveStore,
    request: Request,
    now: i64,
}

pub(crate) fn daily_nudge_cap(level: ProactiveLevel) -> usize {
    match level {
        ProactiveLevel::Proactive => 6,
        ProactiveLevel::Balanced => 3,
        ProactiveLevel::BriefingsOnly | ProactiveLevel::Off => 0,
    }
}

/// Whether the change touches something the bot advised on today.
fn revisits(item: &ProactiveBriefingItem, earlier: &[Delivered]) -> bool {
    synthesis::link_of(item).is_some_and(|link| {
        earlier
            .iter()
            .flat_map(|sent| &sent.recommendations)
            .any(|r| r.evidence_urls.contains(&link))
    })
}

/// Why this run may not happen under `settings` now. A person's own "Run now" is always allowed.
pub(super) fn held_back(
    settings: &HostSettings,
    kind: ProactiveBriefingKind,
    trigger: ProactiveTriggerKind,
    now: i64,
) -> Option<(ProactiveAuditOutcome, &'static str)> {
    if trigger == ProactiveTriggerKind::Manual {
        return None;
    }
    let s = &settings.proactive_bot;
    if !s.enabled || s.proactivity_level == ProactiveLevel::Off {
        return Some((ProactiveAuditOutcome::Paused, "Proactive bot is disabled."));
    }
    if s.is_paused_at(now) {
        return Some((ProactiveAuditOutcome::Paused, "Proactive bot is paused."));
    }
    match kind {
        ProactiveBriefingKind::MorningBriefing if !s.morning_briefing_enabled => Some((
            ProactiveAuditOutcome::NothingToDo,
            "Morning briefings are turned off.",
        )),
        ProactiveBriefingKind::ContextualNudge
            if !s.contextual_nudges_enabled
                || s.proactivity_level == ProactiveLevel::BriefingsOnly =>
        {
            Some((
                ProactiveAuditOutcome::NothingToDo,
                "Contextual nudges are turned off.",
            ))
        }
        // Before any harvest: quiet hours cost no network call, write or token. What changed
        // meanwhile is still unread at its source for the next briefing.
        ProactiveBriefingKind::ContextualNudge
            if is_quiet_hours_now(&settings.notifications, now) =>
        {
            Some((
                ProactiveAuditOutcome::DeferredQuietHours,
                "Deferred during quiet hours.",
            ))
        }
        _ => None,
    }
}

pub async fn run(
    host: &Host,
    store: &ProactiveStore,
    request: Request,
    now: i64,
) -> Result<CycleResult, String> {
    // One cycle at a time. The short lock the other writers share is taken per phase.
    let _cycle = host.bot_services().proactive.cycle_lock.lock().await;
    let cycle = Cycle {
        host,
        store,
        request,
        now,
    };
    let gathered = match cycle.gather().await? {
        Ok(gathered) => gathered,
        Err(done) => return Ok(done),
    };
    let written = cycle.words(&gathered).await?;
    cycle.deliver(gathered, written).await
}

impl Cycle<'_> {
    fn done(&self, outcome: ProactiveAuditOutcome, message: impl Into<String>) -> CycleResult {
        (outcome, None, message.into())
    }

    fn audit(
        &self,
        bot_id: &str,
        outcome: ProactiveAuditOutcome,
        tokens: u32,
        sources: &[String],
        detail: &str,
    ) {
        let r = &self.request;
        let _ = self.store.record_audit(
            bot_id, r.kind, r.trigger, outcome, tokens, sources, detail, self.now,
        );
    }

    /// A scheduled slot is finished; an event or a manual run has none.
    fn close_slot(&self, outcome: ProactiveAuditOutcome) -> Result<(), String> {
        if self.request.trigger == ProactiveTriggerKind::Schedule {
            self.store
                .record_completed_firing(&self.request.firing_id, outcome, self.now)?;
        }
        Ok(())
    }

    /// Phase 1. `Err` is a finished cycle.
    async fn gather(&self) -> Result<Result<Gathered, CycleResult>, String> {
        let (host, store, now) = (self.host, self.store, self.now);
        let r = &self.request;
        let host_settings = host.settings_store().get();
        if let Some((outcome, why)) = held_back(&host_settings, r.kind, r.trigger, now) {
            return Ok(Err(self.done(outcome, why)));
        }
        // Before the lock and the ticket: a slow site must not hold up snooze, reminders or a Hub move.
        let reads = if r.scope == HarvestScope::AllEnabled {
            web_watch::read_due(host, store, &host_settings.proactive_bot, now).await
        } else {
            Vec::new()
        };
        let _guard = host.bot_services().proactive.run_lock.lock().await;
        let _ticket = goat2_host_core::bot::runtime::BotWrite::admit(host)?;
        // Read again: the person may have changed something while a site answered.
        let host_settings = host.settings_store().get();
        if let Some((outcome, why)) = held_back(&host_settings, r.kind, r.trigger, now) {
            return Ok(Err(self.done(outcome, why)));
        }
        let settings = &host_settings.proactive_bot;
        let (id, bot_thread) = authorize_main(host).await?;
        let bot_id = id.as_str();
        if crate::bot::pool::automatic(host)
            && !r.firing_id.split_once(':').is_some_and(|(_, tail)| {
                tail.strip_prefix(bot_id)
                    .is_some_and(|rest| rest.starts_with(':'))
            })
        {
            return Err("proactive firing belongs to a previous Hub main".into());
        }

        let day_key = local_day_key(now, settings.timezone.as_deref());
        let used = store.daily_tokens_used(&day_key)?;
        let budget_left = settings.daily_token_budget.saturating_sub(used);
        if budget_left == 0 {
            self.close_slot(ProactiveAuditOutcome::BudgetPaused)?;
            self.audit(
                bot_id,
                ProactiveAuditOutcome::BudgetPaused,
                0,
                &[],
                "Daily proactive budget reached; pausing until tomorrow.",
            );
            return Ok(Err(self.done(
                ProactiveAuditOutcome::BudgetPaused,
                "Daily proactive token budget reached.",
            )));
        }

        store.wake_expired_snoozes(now)?;
        let manual = r.trigger == ProactiveTriggerKind::Manual;
        // Channels the person was not told about yet are not read either.
        let mut settings = settings.clone();
        settings
            .muted_channels
            .extend(super::super::discovery::untold(store));
        let settings = &settings;
        // An unreadable settings file reads as defaults, which list no channel at all.
        if host.settings_store().is_authoritative() {
            store.retire_channels(&super::super::channels::read_keys(settings))?;
            store.retire_watches(settings, now)?;
        }
        let mut batch = harvest_sources(host, store, settings, r.scope, manual, now).await;
        web_watch::take(&mut batch, settings, reads, now);
        // Slack and Discord text is excluded from project memory by type.
        for (slug, records) in &batch.project_memory_updates {
            if verify_fence_now(host, bot_thread.as_ref()).is_err() {
                break;
            }
            let _ = sync_project_memory_cas(host, slug, records).await;
        }
        if crate::bot::pool::automatic(host) {
            verify_fence_now(host, bot_thread.as_ref())?;
        }
        // Items, drafts and watermarks commit together, so a failed write loses nothing.
        {
            let (store, items, drafts, marks) = (
                store.clone(),
                batch.items,
                batch.drafts,
                batch.pending_watermarks,
            );
            tokio::task::spawn_blocking(move || {
                store.commit_harvest_batch_atomic(&items, &drafts, &marks, DedupStatus::Active, now)
            })
            .await
            .map_err(|e| format!("harvest commit did not run: {e}"))??;
        }

        let nudge = r.kind == ProactiveBriefingKind::ContextualNudge;
        let mut items: Vec<ProactiveBriefingItem> = store
            .list_pending_candidates(!nudge, MAX_PENDING)?
            .into_iter()
            .map(|row| row.item)
            .filter(|item| !is_item_muted(settings, item, now))
            .collect();
        if nudge {
            let earlier = store.delivered_since(now - synthesis::CONTINUITY_MS)?;
            let floor = if settings.proactivity_level == ProactiveLevel::Proactive {
                ProactiveUrgencyTier::Nudge
            } else {
                ProactiveUrgencyTier::Interrupt
            };
            let cooldown_ms = i64::from(settings.nudge_cooldown_minutes) * 60 * 1000;
            items.retain(|item| {
                (item.urgency >= floor || revisits(item, &earlier))
                    && !store
                        .source_in_cooldown(&item.mute_source_id, cooldown_ms, now)
                        .unwrap_or(false)
            });
        }
        if items.is_empty() && manual && r.force_include_recent {
            items = snapshot_recent_open_threads(host, settings);
        }
        if items.is_empty() {
            self.close_slot(ProactiveAuditOutcome::NothingToDo)?;
            self.audit(
                bot_id,
                ProactiveAuditOutcome::NothingToDo,
                0,
                &batch.sources_scanned,
                "No new actionable activity since last check (0 tokens).",
            );
            publish_status_change(host, store);
            return Ok(Err(self.done(
                ProactiveAuditOutcome::NothingToDo,
                "No new activity since last check.",
            )));
        }
        items.sort_by(|a, b| {
            b.urgency
                .cmp(&a.urgency)
                .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
        });
        items.truncate(MAX_ITEMS_PER_BRIEFING);
        Ok(Ok(Gathered {
            bot_id: bot_id.to_owned(),
            items,
            sources_scanned: batch.sources_scanned,
            incomplete_sources: batch.incomplete_sources,
            day_key,
            budget_left,
        }))
    }

    /// The bot whose chat takes the message, or None when only the card is shown.
    fn chat(&self, bot_id: &str) -> Result<Option<BotProfile>, String> {
        let settings = self.host.settings_store().get().proactive_bot;
        if self.request.card_only || settings.delivery_mode == ProactiveDeliveryMode::CardOnly {
            return Ok(None);
        }
        if self.request.kind == ProactiveBriefingKind::ContextualNudge {
            let day = local_day_key(self.now, settings.timezone.as_deref());
            let sent = self
                .store
                .delivered_since(self.now - DAY_MS)?
                .into_iter()
                .filter(|d| {
                    d.kind == ProactiveBriefingKind::ContextualNudge
                        && local_day_key(d.created_at_ms, settings.timezone.as_deref()) == day
                })
                .count();
            if sent >= daily_nudge_cap(settings.proactivity_level) {
                return Ok(None);
            }
        }
        Ok(self
            .host
            .bot(&BotId::from(bot_id))
            .filter(|b| b.archived_at.is_none()))
    }

    async fn words(&self, g: &Gathered) -> Result<Option<Written>, String> {
        let Some(bot) = self.chat(&g.bot_id)? else {
            return Ok(None);
        };
        let context = synthesis::Context {
            preferences: synthesis::preferences(self.host, &bot),
            korean: synthesis::wrote_korean(&synthesis::recent_chat(
                self.host,
                &bot.session_thread_id,
            )),
            recent: synthesis::quotable_chat(self.host, &bot.session_thread_id),
            earlier: self
                .store
                .delivered_since(self.now - synthesis::CONTINUITY_MS)?,
            first: self.store.delivered_since(0)?.is_empty(),
        };
        let written = synthesis::write(
            self.host,
            &bot,
            self.request.kind,
            &g.items,
            &context,
            g.budget_left,
            self.now,
        )
        .await;
        let tokens = match &written {
            Written::Message { tokens, .. }
            | Written::Silent { tokens }
            | Written::Unavailable { tokens, .. } => *tokens,
        };
        self.store.add_daily_tokens(&g.day_key, tokens)?;
        Ok(Some(match written {
            Written::Unavailable { reason, tokens } => {
                tracing::debug!(reason, "proactive message uses the zero-token text");
                Written::Message {
                    delivery: synthesis::plain(
                        self.request.kind,
                        &g.items,
                        context.korean,
                        context.first,
                    ),
                    tokens,
                }
            }
            written => written,
        }))
    }

    /// What the person's settings leave of `items` now, or why nothing may be sent.
    fn allowed(
        &self,
        items: &mut Vec<ProactiveBriefingItem>,
    ) -> Option<(ProactiveAuditOutcome, &'static str)> {
        let settings = self.host.settings_store().get();
        let held = held_back(&settings, self.request.kind, self.request.trigger, self.now);
        items.retain(|item| !is_item_muted(&settings.proactive_bot, item, self.now));
        held.or_else(|| {
            items.is_empty().then_some((
                ProactiveAuditOutcome::NothingToDo,
                "Every source was muted.",
            ))
        })
    }

    /// The model found nothing worth a message: no chat line, no push, no card and no Hub write.
    fn stay_silent(&self, g: &Gathered, tokens: u32) -> Result<CycleResult, String> {
        let _ticket = goat2_host_core::bot::runtime::BotWrite::admit(self.host)?;
        let keys: Vec<String> = g.items.iter().map(|i| i.cause_key.clone()).collect();
        // A nudge held back is left for the morning; a briefing held back is settled.
        let handled = if self.request.kind == ProactiveBriefingKind::ContextualNudge {
            DedupStatus::Deferred
        } else {
            DedupStatus::Dismissed
        };
        self.store.mark_causes_status(&keys, handled, self.now)?;
        self.close_slot(ProactiveAuditOutcome::NothingToDo)?;
        self.audit(
            &g.bot_id,
            ProactiveAuditOutcome::NothingToDo,
            tokens,
            &g.sources_scanned,
            "The bot found nothing worth a message.",
        );
        publish_status_change(self.host, self.store);
        Ok(self.done(
            ProactiveAuditOutcome::NothingToDo,
            "Nothing worth a message.",
        ))
    }

    /// Phase 2.
    async fn deliver(&self, g: Gathered, written: Option<Written>) -> Result<CycleResult, String> {
        let (host, store, now) = (self.host, self.store, self.now);
        let r = &self.request;
        let _guard = host.bot_services().proactive.run_lock.lock().await;
        if let Some(Written::Silent { tokens }) = written {
            return self.stay_silent(&g, tokens);
        }
        let write = host.bot_runtime().begin_bot_write(host).await?;
        let (id, bot_thread) = authorize_main(host).await?;
        if id.as_str() != g.bot_id {
            return Err("the Hub main changed while the message was written".into());
        }
        let bot_id = g.bot_id.as_str();
        let mut items = g.items.clone();
        if let Some((outcome, why)) = self.allowed(&mut items) {
            // Nothing is claimed yet, so the items stay for a later briefing.
            self.audit(bot_id, outcome, 0, &g.sources_scanned, why);
            return Ok(self.done(outcome, why));
        }
        let keys: Vec<String> = items.iter().map(|i| i.cause_key.clone()).collect();
        let (delivery, tokens) = match written {
            Some(Written::Message { delivery, tokens }) => (Some(delivery), tokens),
            Some(Written::Silent { tokens } | Written::Unavailable { tokens, .. }) => {
                (None, tokens)
            }
            None => (None, 0),
        };

        // Claimed before anything is shown: at most once, also across a failover.
        let claimed =
            match claim_before_emit(host, bot_thread.as_ref(), bot_id, &r.firing_id, &keys, now)
                .await?
            {
                ClaimDecision::Claimed(fresh) => fresh,
                ClaimDecision::AlreadyClaimed => {
                    self.close_slot(ProactiveAuditOutcome::NothingToDo)?;
                    self.audit(
                        bot_id,
                        ProactiveAuditOutcome::NothingToDo,
                        tokens,
                        &g.sources_scanned,
                        "Already claimed by Pool firing/cause ledger.",
                    );
                    return Ok(self.done(
                        ProactiveAuditOutcome::NothingToDo,
                        "Already surfaced for this firing.",
                    ));
                }
                ClaimDecision::PoolNotPrimary(why) => {
                    self.audit(
                        bot_id,
                        ProactiveAuditOutcome::PoolNotPrimary,
                        tokens,
                        &g.sources_scanned,
                        &format!("Skipped: Pool brain not primary ({why})."),
                    );
                    return Ok(self.done(
                        ProactiveAuditOutcome::PoolNotPrimary,
                        "Skipped because another Pool machine is primary.",
                    ));
                }
            };
        items.retain(|item| claimed.contains(&item.cause_key));
        if items.is_empty() {
            self.close_slot(ProactiveAuditOutcome::NothingToDo)?;
            return Ok(self.done(
                ProactiveAuditOutcome::NothingToDo,
                "All candidate items were already surfaced.",
            ));
        }

        // The claim may have waited for replication. From here to the append nothing waits, so a
        // stop or a mute saved before this line is obeyed.
        if let Some((outcome, why)) = self.allowed(&mut items) {
            for key in &claimed {
                unclaim_cause(&host.options().data_dir, bot_id, key, now)?;
            }
            self.audit(bot_id, outcome, tokens, &g.sources_scanned, why);
            return Ok(self.done(outcome, why));
        }
        verify_fence_now(host, bot_thread.as_ref())?;
        // Words about items that dropped out since are not sent; the plain list of the rest is.
        let first = store.delivered_since(0)?.is_empty();
        let delivery = delivery.map(|d| {
            if items.len() == g.items.len() {
                d
            } else {
                let korean = d.text.chars().any(|c| ('가'..='힣').contains(&c));
                synthesis::plain(r.kind, &items, korean, first)
            }
        });
        let briefing = self.briefing(&g, items, tokens);
        if !store.insert_briefing_with(&briefing, &[], delivery.as_ref(), now)? {
            return Ok(self.done(
                ProactiveAuditOutcome::NothingToDo,
                "Briefing already recorded for this firing.",
            ));
        }
        if let (Some(delivery), Some(bot)) = (&delivery, host.bot(&id)) {
            say(host, store, &bot, &briefing.id, delivery)?;
        }
        if r.kind == ProactiveBriefingKind::ContextualNudge {
            for item in &briefing.items {
                let _ = store.note_source_nudged(&item.mute_source_id, now);
            }
        }
        let message = format!("Surfaced {} item(s).", briefing.items.len());
        self.audit(
            bot_id,
            ProactiveAuditOutcome::Surfaced,
            tokens,
            &g.sources_scanned,
            &message,
        );
        publish_status_change(host, store);
        write.finish(host).await?;
        Ok((ProactiveAuditOutcome::Surfaced, Some(briefing), message))
    }

    fn briefing(
        &self,
        g: &Gathered,
        items: Vec<ProactiveBriefingItem>,
        tokens: u32,
    ) -> ProactiveBriefing {
        let r = &self.request;
        let settings = self.host.settings_store().get().proactive_bot;
        let name = match r.kind {
            ProactiveBriefingKind::MorningBriefing => "Morning Briefing",
            ProactiveBriefingKind::ContextualNudge => "Needs Attention",
        };
        let plural = if items.len() == 1 { "" } else { "s" };
        ProactiveBriefing {
            id: format!("brf_{}", uuid::Uuid::new_v4().simple()),
            bot_id: g.bot_id.clone(),
            kind: r.kind,
            trigger_kind: r.trigger,
            firing_id: r.firing_id.clone(),
            created_at_ms: self.now,
            title: format!("{name} ({} item{plural})", items.len()),
            summary: build_concise_summary(&items),
            provenance: ProactiveProvenance {
                trigger_kind: r.trigger,
                firing_id: r.firing_id.clone(),
                evaluated_at_ms: self.now,
                timezone: resolve_timezone(settings.timezone.as_deref()).1,
                sources_scanned: g.sources_scanned.clone(),
                incomplete_sources: g.incomplete_sources.clone(),
                token_cost_est: tokens,
                late_catch_up: r.late_catch_up,
            },
            items,
            status: ProactiveBriefingStatus::Unread,
            token_cost_est: tokens,
        }
    }
}

/// Append the message to the main bot's chat. The append itself rings the phone, under the
/// person's quiet hours. A failed append stays pending for [recover_pending].
fn say(
    host: &Host,
    store: &ProactiveStore,
    bot: &BotProfile,
    briefing_id: &str,
    delivery: &Delivery,
) -> Result<(), String> {
    let event = LogEvent::UserNotified(UserNotified {
        work: None,
        run_id: None,
        kind: NotifyKind::Result,
        text: delivery.text.clone(),
        source: Some(NotificationSource::Proactive),
        stall: None,
        webhook: None,
    });
    match host.append(&bot.session_thread_id, vec![event]) {
        Ok(_) => store.settle_delivery(briefing_id, true),
        Err(error) => {
            tracing::warn!(%error, "proactive message not appended; tried again at the next start");
            Ok(())
        }
    }
}

/// Messages saved but not confirmed before a stop of the host: sent once if they are recent, not
/// already in the chat and still wanted, else dropped.
pub(in crate::bot::proactive) fn recover_pending(
    host: &Host,
    store: &ProactiveStore,
    bot_id: &BotId,
    now: i64,
) -> Result<(), String> {
    let pending = store.pending_deliveries(now - DAY_MS)?;
    if pending.is_empty() {
        return Ok(());
    }
    let Some(bot) = host.bot(bot_id).filter(|b| b.archived_at.is_none()) else {
        return Ok(());
    };
    let settings = host.settings_store().get();
    let thread = &bot.session_thread_id;
    let last = host.store().last_seq(thread).unwrap_or_default();
    let (lines, _) = host
        .store()
        .read_page(thread, last + 1, RECOVERY_LINES)
        .map_err(|e| e.to_string())?;
    for sent in pending {
        let already = lines.iter().any(|l| {
            matches!(&l.event, LogEvent::UserNotified(n)
                if n.source == Some(NotificationSource::Proactive) && n.text == sent.text)
        });
        if already {
            store.settle_delivery(&sent.briefing_id, true)?;
        } else if now - sent.created_at_ms > RECOVERY_MS
            || held_back(&settings, sent.kind, ProactiveTriggerKind::Schedule, now).is_some()
        {
            store.settle_delivery(&sent.briefing_id, false)?;
        } else {
            let delivery = Delivery {
                text: sent.text,
                recommendations: sent.recommendations,
            };
            say(host, store, &bot, &sent.briefing_id, &delivery)?;
        }
    }
    Ok(())
}

const MAX_PENDING: usize = MAX_ITEMS_PER_BRIEFING * 4;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const RECOVERY_MS: i64 = 60 * 60 * 1000;
const RECOVERY_LINES: usize = 400;
