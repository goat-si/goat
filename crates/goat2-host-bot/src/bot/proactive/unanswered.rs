//! Private two-hour reminders. Keep only the next fold check per thread in memory.
//! A restart or a lost card stream rebuilds the timers from the local card index.
//! No harvesting, channel drafts, transcript reads, or side effects on the request.

use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::collections::{BTreeSet, HashMap};

use goat2_contracts::{
    ProactiveAuditOutcome, ProactiveBotSettings, ProactiveBriefing, ProactiveBriefingItem,
    ProactiveBriefingKind, ProactiveBriefingStatus, ProactiveLevel, ProactiveProvenance,
    ProactiveSourceKind, ProactiveTriggerKind, ProactiveUrgencyTier, RequestKind, RequestOpened,
    RequestResponseMode, ThreadCard, ThreadId, ThreadKind,
};
use goat2_host_core::core::Host;

use super::checkpoint::{CLAIM_RETENTION_MS, ClaimDecision, claim_before_emit, verify_fence_now};
use super::engine::{MAX_ITEMS_PER_BRIEFING, main_target, publish_status_change};
use super::scheduler::{is_quiet_hours_now, local_day_key, resolve_timezone};
use super::store::{ProactiveStore, sha256_hex};
use crate::bot::{HostBots, decisions, routing, watchdog};

const DELAY_MS: i64 = 2 * 60 * 60 * 1000;
const RETRY_MS: i64 = 5 * 60 * 1000;
const PAGES_PER_PASS: usize = 8;

pub(super) fn enabled(s: &ProactiveBotSettings, now: i64) -> bool {
    s.enabled
        && !s.is_paused_at(now)
        && s.sources.threads_enabled
        && s.contextual_nudges_enabled
        && matches!(
            s.proactivity_level,
            ProactiveLevel::Balanced | ProactiveLevel::Proactive
        )
}

pub(super) fn eligible(card: &ThreadCard) -> bool {
    card.kind == ThreadKind::User
        && card.machine.is_none()
        && card.open_asks > 0
        && card.archived_at.is_none()
        && card.settled_at.is_none()
}

fn timestamp(raw: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|t| t.timestamp_millis())
}

pub(super) fn opened_ms(card: &ThreadCard, req: &RequestOpened, now: i64) -> Option<i64> {
    let opened = timestamp(req.opened_at.as_deref()?)?;
    if !matches!(
        req.kind,
        RequestKind::Approval
            | RequestKind::Question
            | RequestKind::Decision
            | RequestKind::Handoff
            | RequestKind::Signin
            | RequestKind::Secret
    ) || req
        .expires_at
        .as_deref()
        .is_some_and(|at| timestamp(at).is_none_or(|t| t <= now))
        || (req.run_id.is_some()
            && req.run_id != card.active_run_id
            && !matches!(
                req.response_mode,
                Some(RequestResponseMode::Message | RequestResponseMode::Async)
            ))
        || now.saturating_sub(opened) > CLAIM_RETENTION_MS
    {
        return None;
    }
    Some(opened)
}

#[derive(Default)]
struct Page {
    at: i64,
    offset: usize,
    earliest: Option<i64>,
}

impl Page {
    fn arm(&mut self, at: i64) {
        self.earliest = Some(self.earliest.map_or(at, |old| old.min(at)));
    }
}

#[derive(Default)]
pub(super) struct Deadlines {
    not_before: i64,
    /// Requests opened before this never remind ([Self::set_floor]).
    floor: i64,
    ordered: BTreeSet<(i64, ThreadId)>,
    pages: HashMap<ThreadId, Page>,
}

impl Deadlines {
    pub(super) fn reset(&mut self, host: &Host, now: i64) {
        self.ordered.clear();
        self.pages.clear();
        if enabled(&host.settings_store().get().proactive_bot, now)
            && host.store().local_open_asks_count() > 0
        {
            for card in host.store().cards() {
                self.changed(&card, now);
            }
        }
    }

    /// Proactive was first turned on at `baseline`: a request already a day old then is history.
    pub(super) fn set_floor(&mut self, baseline: i64) {
        self.floor = baseline.saturating_sub(super::harvester::FIRST_RUN_MS);
    }

    pub(super) fn remove(&mut self, id: &ThreadId) {
        if let Some(old) = self.pages.remove(id) {
            self.ordered.remove(&(old.at, id.clone()));
        }
    }

    pub(super) fn changed(&mut self, card: &ThreadCard, now: i64) {
        self.remove(&card.id);
        if eligible(card) {
            self.schedule(
                card.id.clone(),
                Page {
                    at: now,
                    ..Default::default()
                },
            );
        }
    }

    fn schedule(&mut self, id: ThreadId, page: Page) {
        self.ordered.insert((page.at, id.clone()));
        self.pages.insert(id, page);
    }

    pub(super) async fn tick(
        &mut self,
        host: &Host,
        store: &ProactiveStore,
        clock: impl Fn() -> i64,
    ) -> Option<i64> {
        let now = clock();
        let first = self.ordered.first()?.0.max(self.not_before);
        if first > now {
            return Some(first);
        }
        let _guard = host.bot_services().proactive.run_lock.lock().await;
        let now = clock();
        for _ in 0..PAGES_PER_PASS {
            let (at, id) = self.ordered.first()?;
            if *at > now {
                break;
            }
            let id = id.clone();
            self.ordered.pop_first();
            let Some(mut page) = self.pages.remove(&id) else {
                continue;
            };
            let result = evaluate(host, store, &id, &mut page, self.floor, &clock).await;
            let emitted = match result {
                Ok(emitted) => emitted,
                Err(error) => {
                    tracing::warn!(%error, "unanswered reminder check failed");
                    page = Page::default();
                    page.arm(now.saturating_add(RETRY_MS));
                    false
                }
            };
            if page.offset > 0 {
                page.at = now.saturating_add(100);
                self.schedule(id, page);
            } else if let Some(at) = page.earliest {
                self.schedule(
                    id,
                    Page {
                        at,
                        ..Default::default()
                    },
                );
            }
            if emitted {
                // Catch-up should never burst one briefing per thread on startup.
                self.not_before = now.saturating_add(15_000);
                break;
            }
        }
        self.ordered
            .first()
            .map(|(at, _)| (*at).max(self.not_before))
    }
}

fn scan(
    host: &Host,
    store: &ProactiveStore,
    id: &ThreadId,
    page: &mut Page,
    floor: i64,
    now: i64,
) -> Result<Vec<ProactiveBriefingItem>, String> {
    let config = host.settings_store().get();
    let s = &config.proactive_bot;
    let start = std::mem::take(&mut page.offset);
    let mut items = Vec::new();
    if !enabled(s, now) || host.is_thread_fenced(id) {
        return Ok(items);
    }
    let Some((card, fold)) = host.store().card_and_fold(id) else {
        if host.store().card(id).is_some() {
            page.arm(now.saturating_add(RETRY_MS));
        }
        return Ok(items);
    };
    let source = card.project_id.as_ref().map_or("workspace", |p| p.as_str());
    if !eligible(&card)
        || s.muted_projects.iter().any(|m| m == source)
        || watchdog::worker_bot(host, &card).is_some()
        || host.keeps_workspace_data(id)
    {
        return Ok(items);
    }
    let wake = match card.snoozed_until.as_deref() {
        None => now,
        Some(raw) => match timestamp(raw) {
            Some(at) => at,
            None => return Ok(items),
        },
    };
    let cooldown = i64::from(s.nudge_cooldown_minutes) * 60_000;
    let end = start.saturating_add(MAX_ITEMS_PER_BRIEFING);
    if end < fold.open_requests.len() {
        page.offset = end;
    }
    for req in fold
        .open_requests
        .iter()
        .skip(start)
        .take(MAX_ITEMS_PER_BRIEFING)
    {
        let Some(opened) = opened_ms(&card, req, now).filter(|opened| *opened >= floor) else {
            continue;
        };
        if routing::route(host, &decisions::item_id(id, req)).is_some() {
            continue;
        }
        let due = opened.saturating_add(DELAY_MS).max(wake);
        if req
            .expires_at
            .as_deref()
            .and_then(timestamp)
            .is_some_and(|at| at <= due)
        {
            continue;
        }
        if due > now {
            page.arm(due);
            continue;
        }
        let hash =
            sha256_hex(format!("{}:{}:{}", id.as_str().len(), id, req.request_id).as_bytes());
        let key = format!("unanswered:{hash}");
        items.push(ProactiveBriefingItem {
            cause_key: key,
            source_kind: ProactiveSourceKind::Threads,
            urgency: ProactiveUrgencyTier::Nudge,
            title: "A request is still waiting".into(),
            summary: "Open the thread to review the request.".into(),
            source_label: "Thread".into(),
            mute_source_id: source.to_owned(),
            updated_at_ms: opened,
            thread_id: Some(id.as_str().to_owned()),
            external_url: None,
            repo: None,
            project_id: card.project_id.as_ref().map(ToString::to_string),
            draft_id: None,
            why_surfaced: "This request has been open for at least two hours.".into(),
            watch: None,
        });
    }
    if !items.is_empty()
        && let Some(at) = store.filter_unanswered(&mut items, id.as_str(), source, cooldown, now)?
    {
        page.arm(at);
    }
    if !items.is_empty()
        && (is_quiet_hours_now(&config.notifications, now)
            || store.daily_tokens_used(&local_day_key(now, s.timezone.as_deref()))?
                >= s.daily_token_budget)
    {
        page.arm(now.saturating_add(RETRY_MS));
        items.clear();
    }
    Ok(items)
}

async fn evaluate(
    host: &Host,
    store: &ProactiveStore,
    id: &ThreadId,
    page: &mut Page,
    floor: i64,
    clock: &impl Fn() -> i64,
) -> Result<bool, String> {
    let now = clock();
    let start = page.offset;
    let items = scan(host, store, id, page, floor, now)?;
    if items.is_empty() {
        return Ok(false);
    }
    let _ticket = goat2_host_core::bot::runtime::BotWrite::admit(host)?;
    let (id_main, bot_thread) = main_target(host)?;
    let bot_id = id_main.as_str();
    let firing_id = format!("unanswered:{}", uuid::Uuid::new_v4().simple());
    let keys: Vec<_> = items.iter().map(|i| i.cause_key.clone()).collect();
    let claimed =
        match claim_before_emit(host, bot_thread.as_ref(), bot_id, &firing_id, &keys, now).await? {
            ClaimDecision::AlreadyClaimed => return Ok(false),
            ClaimDecision::PoolNotPrimary(_) => {
                page.arm(now.saturating_add(RETRY_MS));
                return Ok(false);
            }
            ClaimDecision::Claimed(keys) => keys,
        };

    // The Pool claim can await replication. Re-read the exact open page, deadlines
    // and policy after it returns, without an await between revalidation and insert.
    let now = clock();
    page.offset = start;
    let mut fresh = scan(host, store, id, page, floor, now)?;
    fresh.retain(|item| claimed.contains(&item.cause_key) && items.contains(item));
    if fresh.is_empty() {
        return Ok(false);
    }
    let sources = vec!["threads".to_owned()];
    let settings = host.settings_store().get().proactive_bot;
    let kind = ProactiveBriefingKind::ContextualNudge;
    let trigger = ProactiveTriggerKind::Schedule;
    let briefing = ProactiveBriefing {
        id: format!("brf_{}", uuid::Uuid::new_v4().simple()),
        bot_id: bot_id.to_owned(),
        kind,
        trigger_kind: trigger,
        firing_id: firing_id.clone(),
        created_at_ms: now,
        title: "Waiting for your input".into(),
        summary: format!("{} pending in one thread", fresh.len()),
        items: fresh,
        provenance: ProactiveProvenance {
            trigger_kind: trigger,
            firing_id,
            evaluated_at_ms: now,
            timezone: resolve_timezone(settings.timezone.as_deref()).1,
            sources_scanned: sources.clone(),
            incomplete_sources: Vec::new(),
            token_cost_est: 0,
            late_catch_up: false,
        },
        status: ProactiveBriefingStatus::Unread,
        token_cost_est: 0,
    };
    verify_fence_now(host, bot_thread.as_ref())?;
    if !store.insert_briefing_atomic(&briefing, &[], now)? {
        return Ok(false);
    }
    publish_status_change(host, store);
    store.record_audit(
        bot_id,
        kind,
        trigger,
        ProactiveAuditOutcome::Surfaced,
        0,
        &sources,
        "Private reminder for requests open at least two hours.",
        now,
    )?;
    Ok(true)
}
