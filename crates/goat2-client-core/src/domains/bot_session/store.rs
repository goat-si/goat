//! Stateful deterministic reducer for `MIG-08`: cold-start bot roster reconciliation (`IMG_3526`),
//! GoatBotFull chat tabs, active thread resolution, routines, and pending approval cards.
//!
//! Frame/response ingestion methods live in `store_ingest.rs`.

use std::collections::{BTreeMap, BTreeSet};

use crate::domains::bot_session::message_delivery::MessageDeliveryTracker;
use crate::domains::bot_session::projections::{normalize_raw_thread_id, project_bot_chat_tabs};
use crate::domains::bot_session::rooms::BotMachineSummary;
use crate::domains::bot_session::roster::{
    ALL_ENVIRONMENTS_SCOPE, BOT_ROSTER_CACHE_MAX_SCOPES, BOT_ROSTER_CACHE_TTL_MS,
    normalize_scope_key, profile_to_cached,
};
use crate::domains::bot_session::roster_layout::{BotActivity, count};
use crate::domains::bot_session::types::{
    BOT_SESSION_SCHEMA_VERSION, BotApprovalCard, BotProfileRecord, BotRosterEntryProjection,
    BotRosterSnapshot, BotRoutineProjection, BotSessionDomainError, BotSessionProjection,
    CachedHotShellBot, HostRosterConnectionState, ThreadCardSummary,
};
use crate::mobile_ui_contracts::resolve_bot_color;

#[derive(Debug, Clone, Default)]
pub(super) struct CachedScopeEnvelope {
    pub(super) saved_at_ms: i64,
    pub(super) bots: Vec<CachedHotShellBot>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct EnvironmentRosterState {
    pub(super) live_bots: BTreeMap<String, BotProfileRecord>,
    pub(super) cards: BTreeMap<String, ThreadCardSummary>,
    pub(super) bots_snapshot_ready: bool,
    pub(super) cards_sub_id: Option<String>,
    pub(super) error: Option<String>,
}

impl EnvironmentRosterState {
    /// When the bot last had a message or a run in its session or an open chat tab, else when it was made. An empty tab
    /// does not count.
    fn last_activity_at_ms(&self, profile: &BotProfileRecord) -> Option<i64> {
        profile
            .open_thread_ids()
            .filter_map(|thread_id| self.cards.get(thread_id))
            .filter(|card| !card.is_archived)
            .filter_map(|card| {
                card.last_activity_at_ms.or_else(|| {
                    card.created_at_ms
                        .filter(|_| card.thread_id == profile.session_thread_id)
                })
            })
            .max()
    }
}

/// Pure, deterministic GoatBotFull domain store owned by `BotSessionStoreHandle`.
#[derive(Debug, Clone, Default)]
pub struct BotSessionStore {
    pub(super) hosts: BTreeMap<String, HostRosterConnectionState>,
    pub(super) env_states: BTreeMap<String, EnvironmentRosterState>,
    /// Keyed by `(normalized_scope, environment_id)` so updating one host's cache slice inside
    /// `"__all__"` never mutates or extends the TTL of other environments.
    pub(super) cached_scopes: BTreeMap<(String, String), CachedScopeEnvelope>,
    pub(super) routines_by_env: BTreeMap<String, Vec<BotRoutineProjection>>,
    pub(super) approvals_by_env_thread: BTreeMap<(String, String), Vec<BotApprovalCard>>,
    pub(super) active_tab_by_env_bot: BTreeMap<(String, String), String>,
    pub(super) deliveries_by_env_thread: BTreeMap<(String, String), MessageDeliveryTracker>,
}

impl BotSessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Hydrates cold-start cached hot-shell bots for `scope_key` (`"__all__"` or explicit
    /// `environment_id`). Empty slices are ignored so cold-start empties never wipe a good cache.
    pub fn hydrate_hot_shell_bots(
        &mut self,
        scope_key: &str,
        bots: Vec<CachedHotShellBot>,
        now_ms: i64,
    ) -> Result<i32, BotSessionDomainError> {
        let normalized_scope = normalize_scope_key(scope_key);
        let mut seen = BTreeSet::new();
        let mut by_env: BTreeMap<String, Vec<CachedHotShellBot>> = BTreeMap::new();
        let mut total = 0usize;

        for mut bot in bots {
            let env_id = bot.environment_id.trim().to_owned();
            let bot_id = bot.bot_id.trim().to_owned();
            if env_id.is_empty() || bot_id.is_empty() {
                continue;
            }
            if normalized_scope != ALL_ENVIRONMENTS_SCOPE && env_id != normalized_scope {
                continue;
            }
            if !seen.insert((env_id.clone(), bot_id.clone())) {
                continue;
            }
            bot.environment_id = env_id.clone();
            bot.bot_id = bot_id;
            bot.session_thread_id = normalize_raw_thread_id(&bot.session_thread_id);
            by_env.entry(env_id).or_default().push(bot);
            total += 1;
        }
        if total == 0 {
            return Ok(0);
        }

        for (env_id, env_bots) in by_env {
            self.cached_scopes.insert(
                (normalized_scope.clone(), env_id),
                CachedScopeEnvelope {
                    saved_at_ms: now_ms,
                    bots: env_bots,
                },
            );
        }
        self.evict_excess_cache_scopes();
        Ok(i32::try_from(total).unwrap_or(i32::MAX))
    }

    /// Updates connection & capability metadata for a host environment.
    ///
    /// Transitioning offline or auth-expired clears live transient readiness (`bots_snapshot_ready`)
    /// while preserving cached hot-shell bots for seamless offline rendering.
    pub fn set_host_connection_state(&mut self, mut host: HostRosterConnectionState) {
        let env_id = host.environment_id.trim().to_owned();
        if env_id.is_empty() {
            return;
        }
        host.environment_id = env_id.clone();
        if host.machine_label.trim().is_empty() {
            host.machine_label = env_id.clone();
        }
        let went_unavailable = !host.is_online || host.auth_expired;
        self.hosts.insert(env_id.clone(), host);
        let env = self.env_states.entry(env_id).or_default();
        if went_unavailable {
            env.live_bots.clear();
            env.bots_snapshot_ready = false;
            env.cards_sub_id = None;
            env.error = None;
        }
    }

    /// Deterministic `is_bots_syncing` boolean for either `"__all__"` or an explicit `environment_id`.
    pub fn is_bots_syncing(&self, scope_key: &str) -> bool {
        let normalized = normalize_scope_key(scope_key);
        self.target_environment_ids(&normalized)
            .into_iter()
            .any(|env_id| self.is_env_syncing(&env_id))
    }

    /// Reconciles cached hot-shell bots, incremental `bot_changed`, `cards_caught_up`, and
    /// thread card status into a deterministic `BotRosterSnapshot`.
    pub fn project_roster(&self, scope_key: &str, now_ms: i64) -> BotRosterSnapshot {
        let normalized = normalize_scope_key(scope_key);
        let target_envs = self.target_environment_ids(&normalized);
        let mut entries = Vec::new();
        let mut ready_environments = Vec::new();
        let mut syncing_environments = Vec::new();
        let mut cached_fallback_environments = Vec::new();
        let mut seen_keys = BTreeSet::new();
        let mut machines = BotMachineSummary {
            online: 0,
            total: count(target_envs.len()),
        };

        for env_id in target_envs {
            let Some(host) = self.hosts.get(&env_id) else {
                continue;
            };
            machines.online += i32::from(host.is_online && !host.auth_expired);
            let env_state = self.env_states.get(&env_id);
            let live_ready = env_state.is_some_and(|s| s.bots_snapshot_ready);
            let has_error = env_state.is_some_and(|s| s.error.is_some());
            let has_live_bots = env_state.is_some_and(|s| !s.live_bots.is_empty());

            if host.is_online && !host.auth_expired {
                if live_ready {
                    ready_environments.push(env_id.clone());
                    if let Some(state) = env_state {
                        self.push_live_entries(host, state, &mut seen_keys, &mut entries);
                    }
                } else if !has_error {
                    syncing_environments.push(env_id.clone());
                    if has_live_bots {
                        if let Some(state) = env_state {
                            self.push_live_entries(host, state, &mut seen_keys, &mut entries);
                        }
                    } else {
                        let cached = self.cached_bots_for_env(&normalized, &env_id, now_ms);
                        if !cached.is_empty() {
                            cached_fallback_environments.push(env_id.clone());
                            self.push_cached_entries(
                                host,
                                true,
                                &cached,
                                &mut seen_keys,
                                &mut entries,
                            );
                        }
                    }
                } else {
                    // Sync error before authoritative ready: preserve unexpired cached hot-shell
                    // fallback instead of blanking the roster (`IMG_3526`).
                    let cached = self.cached_bots_for_env(&normalized, &env_id, now_ms);
                    if !cached.is_empty() {
                        cached_fallback_environments.push(env_id.clone());
                        self.push_cached_entries(host, true, &cached, &mut seen_keys, &mut entries);
                    }
                }
            } else {
                let cached = self.cached_bots_for_env(&normalized, &env_id, now_ms);
                if !cached.is_empty() {
                    cached_fallback_environments.push(env_id.clone());
                    self.push_cached_entries(host, false, &cached, &mut seen_keys, &mut entries);
                }
            }
        }

        entries.sort_by(|a, b| {
            b.is_main
                .cmp(&a.is_main)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.environment_id.cmp(&b.environment_id))
                .then_with(|| a.bot_id.cmp(&b.bot_id))
        });

        assign_roster_keys(&mut entries);

        let is_bots_syncing = !syncing_environments.is_empty();
        BotRosterSnapshot {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            scope_key: normalized,
            is_bots_syncing,
            entries,
            ready_environments,
            syncing_environments,
            cached_fallback_environments,
            machines,
        }
    }

    /// Projects the full GoatBotFull session state (tabs, active thread, bound routines, approvals).
    pub fn project_bot_session(
        &self,
        environment_id: &str,
        bot_id: &str,
    ) -> Result<BotSessionProjection, BotSessionDomainError> {
        let env_id = environment_id.trim();
        let bid = bot_id.trim();
        let profile = self.resolve_profile(env_id, bid).ok_or_else(|| {
            BotSessionDomainError::BotNotFound {
                environment_id: env_id.to_owned(),
                bot_id: bid.to_owned(),
            }
        })?;
        let host = self.hosts.get(env_id);
        let requested_active = self
            .active_tab_by_env_bot
            .get(&(env_id.to_owned(), bid.to_owned()))
            .map(String::as_str);
        let tabs = project_bot_chat_tabs(&profile, requested_active);
        let routines = self.project_routines(env_id, Some(bid));
        let approvals = self.project_approvals(env_id, &tabs.active_thread_id);
        let message_deliveries = self
            .deliveries_by_env_thread
            .get(&(env_id.to_owned(), tabs.active_thread_id.clone()))
            .map(MessageDeliveryTracker::project)
            .unwrap_or_default();
        let pending_approval_count = i32::try_from(approvals.len()).unwrap_or(i32::MAX);
        let transport_environment_id = profile
            .transport_environment_id
            .clone()
            .unwrap_or_else(|| env_id.to_owned());

        Ok(BotSessionProjection {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            bot_id: profile.bot_id,
            environment_id: env_id.to_owned(),
            transport_environment_id,
            is_remote_hub: profile.is_remote_hub || host.is_some_and(|h| h.is_remote_hub),
            bot_name: profile.name,
            is_main: profile.is_main,
            is_online: host.is_some_and(|h| h.is_online && !h.auth_expired),
            can_operate: host.is_some_and(|h| h.can_operate),
            can_manage_routines: host.is_some_and(|h| h.can_manage_routines),
            tabs,
            routines,
            approvals,
            pending_approval_count,
            is_bots_syncing: self.is_bots_syncing(env_id),
            message_deliveries,
        })
    }

    /// Returns routines for `environment_id`, optionally filtered to those bound to `bot_id`'s
    /// session thread or chat tabs (matching RN `botRoutines.ts:38-40`).
    pub fn project_routines(
        &self,
        environment_id: &str,
        bot_id: Option<&str>,
    ) -> Vec<BotRoutineProjection> {
        let env_id = environment_id.trim();
        let Some(all) = self.routines_by_env.get(env_id) else {
            return Vec::new();
        };
        let Some(bid) = bot_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return all.clone();
        };
        let Some(profile) = self.resolve_profile(env_id, bid) else {
            return Vec::new();
        };
        let mut owned_threads = BTreeSet::new();
        let session_tid = normalize_raw_thread_id(&profile.session_thread_id);
        if !session_tid.is_empty() {
            owned_threads.insert(session_tid);
        }
        for tab in &profile.chat_tabs {
            let tid = normalize_raw_thread_id(&tab.thread_id);
            if !tid.is_empty() {
                owned_threads.insert(tid);
            }
        }
        all.iter()
            .filter(|routine| {
                routine
                    .bound_thread_id
                    .as_deref()
                    .is_some_and(|bound| owned_threads.contains(bound))
            })
            .cloned()
            .collect()
    }

    /// Returns open approval cards for `(environment_id, thread_id)`.
    pub fn project_approvals(&self, environment_id: &str, thread_id: &str) -> Vec<BotApprovalCard> {
        let env_id = environment_id.trim();
        let tid = normalize_raw_thread_id(thread_id);
        self.approvals_by_env_thread
            .get(&(env_id.to_owned(), tid))
            .cloned()
            .unwrap_or_default()
    }

    fn is_env_syncing(&self, env_id: &str) -> bool {
        let Some(host) = self.hosts.get(env_id) else {
            return false;
        };
        if !host.is_online || host.auth_expired {
            return false;
        }
        match self.env_states.get(env_id) {
            Some(state) => !state.bots_snapshot_ready && state.error.is_none(),
            None => true,
        }
    }

    fn target_environment_ids(&self, normalized_scope: &str) -> Vec<String> {
        if normalized_scope == ALL_ENVIRONMENTS_SCOPE {
            self.hosts.keys().cloned().collect()
        } else if self.hosts.contains_key(normalized_scope) {
            vec![normalized_scope.to_owned()]
        } else {
            Vec::new()
        }
    }

    pub(super) fn resolve_profile(&self, env_id: &str, bot_id: &str) -> Option<BotProfileRecord> {
        if let Some(live) = self
            .env_states
            .get(env_id)
            .and_then(|s| s.live_bots.get(bot_id))
        {
            return Some(live.clone());
        }
        for scope in [env_id, ALL_ENVIRONMENTS_SCOPE] {
            if let Some(envelope) = self
                .cached_scopes
                .get(&(scope.to_owned(), env_id.to_owned()))
                && let Some(cached) = envelope.bots.iter().find(|b| b.bot_id == bot_id)
            {
                return Some(BotProfileRecord {
                    bot_id: cached.bot_id.clone(),
                    environment_id: cached.environment_id.clone(),
                    name: cached.name.clone(),
                    purpose: cached.purpose.clone(),
                    is_main: cached.is_main,
                    is_archived: false,
                    session_thread_id: cached.session_thread_id.clone(),
                    face: cached.face.clone(),
                    default_model: None,
                    chat_tabs: Vec::new(),
                    is_remote_hub: false,
                    transport_environment_id: None,
                });
            }
        }
        None
    }

    fn cached_bots_for_env(
        &self,
        normalized_scope: &str,
        env_id: &str,
        now_ms: i64,
    ) -> Vec<CachedHotShellBot> {
        let primary_scope = if normalized_scope == ALL_ENVIRONMENTS_SCOPE {
            ALL_ENVIRONMENTS_SCOPE
        } else {
            normalized_scope
        };
        let fallback_scope = if normalized_scope == ALL_ENVIRONMENTS_SCOPE {
            env_id
        } else {
            ALL_ENVIRONMENTS_SCOPE
        };
        for scope in [primary_scope, fallback_scope] {
            if let Some(env_cache) = self
                .cached_scopes
                .get(&(scope.to_owned(), env_id.to_owned()))
            {
                let age = now_ms.saturating_sub(env_cache.saved_at_ms);
                if (0..=BOT_ROSTER_CACHE_TTL_MS).contains(&age) && !env_cache.bots.is_empty() {
                    return env_cache.bots.clone();
                }
            }
        }
        Vec::new()
    }

    fn push_live_entries(
        &self,
        host: &HostRosterConnectionState,
        state: &EnvironmentRosterState,
        seen_keys: &mut BTreeSet<(String, String)>,
        out: &mut Vec<BotRosterEntryProjection>,
    ) {
        for profile in state.live_bots.values() {
            if !seen_keys.insert((host.environment_id.clone(), profile.bot_id.clone())) {
                continue;
            }
            let session_card = state.cards.get(&profile.session_thread_id);
            let owned_asks_count = state
                .cards
                .values()
                .filter(|c| {
                    !c.is_archived
                        && c.needs_attention
                        && !c.is_usage_limit
                        && c.bot_id.as_deref() == Some(profile.bot_id.as_str())
                        && c.thread_id != profile.session_thread_id
                })
                .count();
            let owned_asks = i32::try_from(owned_asks_count).unwrap_or(i32::MAX);
            let open_cards: Vec<&ThreadCardSummary> = profile
                .open_thread_ids()
                .filter_map(|thread_id| state.cards.get(thread_id))
                .filter(|card| !card.is_archived)
                .collect();
            let waiting = owned_asks > 0 || open_cards.iter().any(|card| card.needs_attention);
            let working = !waiting && open_cards.iter().any(|card| card.is_running);
            let unread_count = open_cards
                .iter()
                .fold(0i32, |sum, card| sum.saturating_add(card.unread_count));
            // The session's own run first; else the open chat that has worked longest.
            let started_at_ms = session_card
                .and_then(|card| card.active_run_started_at_ms)
                .or_else(|| {
                    open_cards
                        .iter()
                        .filter(|card| card.is_running)
                        .filter_map(|card| card.active_run_started_at_ms)
                        .min()
                });
            let active_thread_id = self
                .active_tab_by_env_bot
                .get(&(host.environment_id.clone(), profile.bot_id.clone()))
                .cloned()
                .or_else(|| {
                    (!profile.session_thread_id.is_empty())
                        .then(|| profile.session_thread_id.clone())
                });
            out.push(BotRosterEntryProjection {
                key: String::new(),
                color: resolve_bot_color(profile.face.color.as_deref().unwrap_or_default()),
                activity: if waiting {
                    BotActivity::NeedsYou
                } else if working {
                    BotActivity::Working
                } else {
                    BotActivity::Idle
                },
                unread_count,
                session_archived: session_card.is_some_and(|card| card.is_archived),
                bot_id: profile.bot_id.clone(),
                environment_id: host.environment_id.clone(),
                machine_label: host.machine_label.clone(),
                name: profile.name.clone(),
                purpose: profile.purpose.clone(),
                is_main: profile.is_main,
                session_thread_id: profile.session_thread_id.clone(),
                face: profile.face.clone(),
                from_cache: false,
                is_online: true,
                waiting,
                working,
                owned_asks,
                active_thread_id,
                started_at_ms,
                latest_answer: session_card.and_then(|c| c.latest_answer.clone()),
                last_activity_at_ms: state.last_activity_at_ms(profile),
                default_model: profile.default_model.clone(),
            });
        }
    }

    fn push_cached_entries(
        &self,
        host: &HostRosterConnectionState,
        is_online: bool,
        cached: &[CachedHotShellBot],
        seen_keys: &mut BTreeSet<(String, String)>,
        out: &mut Vec<BotRosterEntryProjection>,
    ) {
        for bot in cached {
            if !seen_keys.insert((host.environment_id.clone(), bot.bot_id.clone())) {
                continue;
            }
            out.push(BotRosterEntryProjection {
                key: String::new(),
                color: resolve_bot_color(bot.face.color.as_deref().unwrap_or_default()),
                activity: if is_online {
                    BotActivity::Idle
                } else {
                    BotActivity::Offline
                },
                unread_count: 0,
                session_archived: false,
                bot_id: bot.bot_id.clone(),
                environment_id: host.environment_id.clone(),
                machine_label: host.machine_label.clone(),
                name: bot.name.clone(),
                purpose: bot.purpose.clone(),
                is_main: bot.is_main,
                session_thread_id: bot.session_thread_id.clone(),
                face: bot.face.clone(),
                from_cache: true,
                is_online,
                waiting: false,
                working: false,
                owned_asks: 0,
                active_thread_id: (!bot.session_thread_id.is_empty())
                    .then(|| bot.session_thread_id.clone()),
                started_at_ms: None,
                latest_answer: None,
                last_activity_at_ms: bot.last_activity_at_ms,
                default_model: None,
            });
        }
    }

    pub(super) fn sync_cache_after_authoritative_snapshot(&mut self, env_id: &str, now_ms: i64) {
        let fresh: Vec<CachedHotShellBot> = self
            .env_states
            .get(env_id)
            .map(|s| {
                s.live_bots
                    .values()
                    .map(|profile| profile_to_cached(profile, s.last_activity_at_ms(profile)))
                    .collect()
            })
            .unwrap_or_default();

        for scope in [env_id, ALL_ENVIRONMENTS_SCOPE] {
            let key = (scope.to_owned(), env_id.to_owned());
            if fresh.is_empty() {
                self.cached_scopes.remove(&key);
            } else {
                self.cached_scopes.insert(
                    key,
                    CachedScopeEnvelope {
                        saved_at_ms: now_ms,
                        bots: fresh.clone(),
                    },
                );
            }
        }
        self.evict_excess_cache_scopes();
    }

    fn evict_excess_cache_scopes(&mut self) {
        while self.cached_scopes.len() > BOT_ROSTER_CACHE_MAX_SCOPES * 2 {
            let oldest_key = self
                .cached_scopes
                .iter()
                .min_by_key(|(_, v)| v.saved_at_ms)
                .map(|(k, _)| k.clone());
            match oldest_key {
                Some(key) => {
                    self.cached_scopes.remove(&key);
                }
                None => break,
            }
        }
    }
}

/// Gives every row the id its pin is saved under. A bot id two machines share is scoped by its machine.
fn assign_roster_keys(entries: &mut [BotRosterEntryProjection]) {
    let mut held: BTreeMap<String, usize> = BTreeMap::new();
    for entry in entries.iter() {
        *held.entry(entry.bot_id.clone()).or_default() += 1;
    }
    for entry in entries {
        let shared = held.get(&entry.bot_id).is_some_and(|held| *held > 1);
        entry.key = if shared && !entry.bot_id.contains("::") {
            format!("{}::{}", entry.environment_id, entry.bot_id)
        } else {
            entry.bot_id.clone()
        };
    }
}
