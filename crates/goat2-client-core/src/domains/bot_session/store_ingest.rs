//! Ingestion methods for `BotSessionStore` (host frames, `bot_chat_tab` responses, routines,
//! thread approval pages, and tab selection).

use serde_json::{Map, Value};

use crate::domains::bot_session::approvals::{
    apply_approval_log_line, decode_approval_card, parse_approvals_from_page_json,
};
use crate::domains::bot_session::message_delivery::MessageDeliveryTracker;
use crate::domains::bot_session::projections::{
    normalize_raw_thread_id, parse_routines_from_json, project_bot_chat_tabs,
};
use crate::domains::bot_session::roster::{parse_bot_profile_value, parse_thread_card_summary};
use crate::domains::bot_session::store::{BotSessionStore, EnvironmentRosterState};
use crate::domains::bot_session::types::{
    BOT_SESSION_SCHEMA_VERSION, BotApprovalCard, BotChatTabsProjection, BotFrameIngestOutcome,
    BotRoutineProjection, BotSessionDomainError, HostRosterConnectionState,
};

fn frame_sub_id(obj: &Map<String, Value>) -> Option<String> {
    obj.get("subId")
        .or_else(|| obj.get("sub_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn has_non_null_machine(obj: &Map<String, Value>) -> bool {
    obj.get("machine").is_some_and(|v| !v.is_null())
}

/// The log lines of a read_page answer, oldest first.
fn page_lines(raw_page_json: &str) -> Result<Vec<Value>, BotSessionDomainError> {
    let root: Value =
        serde_json::from_str(raw_page_json).map_err(|e| BotSessionDomainError::InvalidJson {
            reason: e.to_string(),
        })?;
    let page = root.get("page").unwrap_or(&root);
    let mut lines = ["lines", "items", "messages"]
        .iter()
        .find_map(|key| page.get(*key).and_then(Value::as_array).cloned())
        .unwrap_or_default();
    lines.sort_by_key(|line| line.get("seq").and_then(Value::as_u64));
    Ok(lines)
}

/// Checks whether a cards-subscription frame matches `env.cards_sub_id` (binding it on first
/// observation when `cards_sub_id` is unset).
fn accept_cards_subscription(env: &mut EnvironmentRosterState, sub_id: Option<&str>) -> bool {
    match (env.cards_sub_id.as_deref(), sub_id) {
        (Some(active), Some(incoming)) => active == incoming,
        (None, Some(incoming)) => {
            env.cards_sub_id = Some(incoming.to_owned());
            true
        }
        _ => true,
    }
}

impl BotSessionStore {
    fn deliveries(&mut self, env_id: &str, raw_thread_id: &str) -> &mut MessageDeliveryTracker {
        let key = (env_id.to_owned(), normalize_raw_thread_id(raw_thread_id));
        self.deliveries_by_env_thread.entry(key).or_default()
    }

    /// Joins the message states of a page with those of the live lines.
    fn ingest_page_deliveries(
        &mut self,
        env_id: &str,
        thread_id: &str,
        raw_page_json: &str,
    ) -> Result<(), BotSessionDomainError> {
        let mut page = MessageDeliveryTracker::default();
        for line in page_lines(raw_page_json)? {
            if let Some(line) = line.as_object() {
                page.apply_line(line)?;
            }
        }
        self.deliveries(env_id, thread_id).join(page)
    }

    /// Ingests one raw host WebSocket JSON frame for `environment_id`.
    ///
    /// Critical `IMG_3526` invariants enforced:
    /// - Early `card_changed` / `cards_changed` / `card_removed` frames update thread card metadata
    ///   ONLY and NEVER wipe cached bots or mark `bots_snapshot_ready = true`.
    /// - `cards_reset` clears live bots and sets `bots_snapshot_ready = false` while keeping
    ///   cached hot-shell bots intact until `cards_caught_up` seals the new snapshot.
    /// - `bot_changed` supports both `botId` and `id` fallback and removes archived bots.
    /// - `"error"` frames only affect roster sync when their `subId` matches the active cards
    ///   subscription; unrelated topic/RPC errors are ignored.
    /// - `cards_caught_up` recovers cleanly and seals `bots_snapshot_ready = true`.
    /// - Canonical `thread_reset`, `thread_event`, and `thread_event_batch` frames project live
    ///   pending approval cards.
    pub fn ingest_host_frame_json(
        &mut self,
        environment_id: &str,
        raw_frame_json: &str,
        now_ms: i64,
    ) -> Result<BotFrameIngestOutcome, BotSessionDomainError> {
        let env_id = environment_id.trim();
        if env_id.is_empty() {
            return Err(BotSessionDomainError::InvalidInput {
                field: "environmentId".to_owned(),
                reason: "must not be empty".to_owned(),
            });
        }
        let root: Value = serde_json::from_str(raw_frame_json).map_err(|e| {
            BotSessionDomainError::InvalidJson {
                reason: e.to_string(),
            }
        })?;
        let obj = root
            .as_object()
            .ok_or_else(|| BotSessionDomainError::InvalidJson {
                reason: "host frame must be a JSON object".to_owned(),
            })?;
        let frame_type = obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();

        let host_is_remote = self.hosts.get(env_id).is_some_and(|h| h.is_remote_hub);
        let has_machine_field = has_non_null_machine(obj);
        let sub_id = frame_sub_id(obj);

        let handled = match frame_type.as_str() {
            "phone_hello" => {
                if let Some(scopes) = obj.get("scopes").and_then(Value::as_array) {
                    let can_operate = scopes
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|s| s == "orchestration:operate");
                    let can_write_settings = scopes
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|s| s == "settings:write");
                    let host = self.hosts.entry(env_id.to_owned()).or_insert_with(|| {
                        HostRosterConnectionState {
                            environment_id: env_id.to_owned(),
                            machine_label: env_id.to_owned(),
                            is_online: true,
                            auth_expired: false,
                            can_operate,
                            can_manage_routines: can_write_settings,
                            is_remote_hub: false,
                            pool_owner_node_id: None,
                        }
                    });
                    host.can_operate = can_operate;
                    host.can_manage_routines = can_write_settings;
                }
                true
            }
            "cards_reset" if !has_machine_field || host_is_remote => {
                let env = self.env_states.entry(env_id.to_owned()).or_default();
                env.cards_sub_id = sub_id;
                env.live_bots.clear();
                env.cards.clear();
                env.bots_snapshot_ready = false;
                env.error = None;
                true
            }
            "card_changed" if !has_machine_field || host_is_remote => {
                let env = self.env_states.entry(env_id.to_owned()).or_default();
                if accept_cards_subscription(env, sub_id.as_deref())
                    && let Some(card_obj) = obj.get("card").and_then(Value::as_object)
                    && (host_is_remote || !has_non_null_machine(card_obj))
                    && let Some(summary) = parse_thread_card_summary(card_obj)
                {
                    env.cards.insert(summary.thread_id.clone(), summary);
                }
                true
            }
            "cards_changed" if !has_machine_field || host_is_remote => {
                let env = self.env_states.entry(env_id.to_owned()).or_default();
                if accept_cards_subscription(env, sub_id.as_deref())
                    && let Some(arr) = obj.get("cards").and_then(Value::as_array)
                {
                    for card_obj in arr.iter().filter_map(Value::as_object) {
                        if (host_is_remote || !has_non_null_machine(card_obj))
                            && let Some(summary) = parse_thread_card_summary(card_obj)
                        {
                            env.cards.insert(summary.thread_id.clone(), summary);
                        }
                    }
                }
                true
            }
            "card_removed" if !has_machine_field || host_is_remote => {
                let env = self.env_states.entry(env_id.to_owned()).or_default();
                if accept_cards_subscription(env, sub_id.as_deref())
                    && let Some(raw_tid) = obj
                        .get("threadId")
                        .or_else(|| obj.get("id"))
                        .and_then(Value::as_str)
                {
                    let tid = normalize_raw_thread_id(raw_tid);
                    env.cards.remove(&tid);
                }
                true
            }
            "bot_changed" if !has_machine_field || host_is_remote => {
                let bot_val = obj.get("bot").unwrap_or(&root);
                if let Some(profile) =
                    parse_bot_profile_value(env_id, bot_val, host_is_remote, None)
                {
                    let (accepted, is_ready) = {
                        let env = self.env_states.entry(env_id.to_owned()).or_default();
                        if !accept_cards_subscription(env, sub_id.as_deref()) {
                            (false, false)
                        } else {
                            env.error = None;
                            if profile.is_archived {
                                env.live_bots.remove(&profile.bot_id);
                            } else {
                                env.live_bots.insert(profile.bot_id.clone(), profile);
                            }
                            (true, env.bots_snapshot_ready)
                        }
                    };
                    if accepted && is_ready {
                        self.sync_cache_after_authoritative_snapshot(env_id, now_ms);
                    }
                    accepted
                } else {
                    false
                }
            }
            "bot_removed" if !has_machine_field || host_is_remote => {
                if let Some(bot_id) = obj
                    .get("botId")
                    .or_else(|| obj.get("bot_id"))
                    .or_else(|| obj.get("id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let (accepted, is_ready) = {
                        let env = self.env_states.entry(env_id.to_owned()).or_default();
                        if !accept_cards_subscription(env, sub_id.as_deref()) {
                            (false, false)
                        } else {
                            env.live_bots.remove(bot_id);
                            (true, env.bots_snapshot_ready)
                        }
                    };
                    if accepted && is_ready {
                        self.sync_cache_after_authoritative_snapshot(env_id, now_ms);
                    }
                    accepted
                } else {
                    false
                }
            }
            "bot_roster" | "list_bots_result" => {
                let arr_opt = obj
                    .get("bots")
                    .or_else(|| obj.get("entries"))
                    .or_else(|| obj.get("roster"))
                    .or_else(|| obj.get("value").and_then(|v| v.get("bots")))
                    .and_then(Value::as_array);
                if let Some(arr) = arr_opt {
                    let env = self.env_states.entry(env_id.to_owned()).or_default();
                    env.live_bots.clear();
                    env.error = None;
                    for item in arr {
                        if let Some(profile) =
                            parse_bot_profile_value(env_id, item, host_is_remote, None)
                            && !profile.is_archived
                        {
                            env.live_bots.insert(profile.bot_id.clone(), profile);
                        }
                    }
                    env.bots_snapshot_ready = true;
                    self.sync_cache_after_authoritative_snapshot(env_id, now_ms);
                    true
                } else {
                    false
                }
            }
            "cards_caught_up" if !has_machine_field || host_is_remote => {
                let accepted = {
                    let env = self.env_states.entry(env_id.to_owned()).or_default();
                    if accept_cards_subscription(env, sub_id.as_deref()) {
                        env.error = None;
                        env.bots_snapshot_ready = true;
                        true
                    } else {
                        false
                    }
                };
                if accepted {
                    self.sync_cache_after_authoritative_snapshot(env_id, now_ms);
                }
                accepted
            }
            "thread_reset" if !has_machine_field || host_is_remote => {
                if let Some(raw_tid) = obj
                    .get("threadId")
                    .or_else(|| obj.get("thread_id"))
                    .and_then(Value::as_str)
                {
                    let tid = normalize_raw_thread_id(raw_tid);
                    let key = (env_id.to_owned(), tid);
                    self.approvals_by_env_thread.remove(&key);
                    self.deliveries_by_env_thread.remove(&key);
                    true
                } else {
                    false
                }
            }
            // A compact replay carries the queue of the lines it left out.
            "thread_caught_up" if !has_machine_field || host_is_remote => {
                if let Some(raw_tid) = obj
                    .get("threadId")
                    .or_else(|| obj.get("thread_id"))
                    .and_then(Value::as_str)
                    && obj.get("fold").is_some_and(Value::is_object)
                {
                    self.deliveries(env_id, raw_tid).apply_caught_up(obj)?;
                    true
                } else {
                    false
                }
            }
            "thread_event" if !has_machine_field || host_is_remote => {
                if let Some(raw_tid) = obj
                    .get("threadId")
                    .or_else(|| obj.get("thread_id"))
                    .and_then(Value::as_str)
                    && let Some(line_obj) = obj.get("line").and_then(Value::as_object)
                {
                    let tid = normalize_raw_thread_id(raw_tid);
                    let can_operate = self.hosts.get(env_id).is_some_and(|h| h.can_operate);
                    let list = self
                        .approvals_by_env_thread
                        .entry((env_id.to_owned(), tid.clone()))
                        .or_default();
                    apply_approval_log_line(list, &tid, line_obj, can_operate);
                    self.deliveries(env_id, raw_tid).apply_line(line_obj)?;
                    true
                } else {
                    false
                }
            }
            "thread_event_batch" if !has_machine_field || host_is_remote => {
                if let Some(raw_tid) = obj
                    .get("threadId")
                    .or_else(|| obj.get("thread_id"))
                    .and_then(Value::as_str)
                    && let Some(lines) = obj.get("lines").and_then(Value::as_array)
                {
                    let tid = normalize_raw_thread_id(raw_tid);
                    let can_operate = self.hosts.get(env_id).is_some_and(|h| h.can_operate);
                    let mut indexed: Vec<(usize, Option<i64>, &Map<String, Value>)> = lines
                        .iter()
                        .enumerate()
                        .filter_map(|(i, v)| {
                            let line_obj = v.as_object()?;
                            Some((i, line_obj.get("seq").and_then(Value::as_i64), line_obj))
                        })
                        .collect();
                    indexed.sort_by(|a, b| match (a.1, b.1) {
                        (Some(sa), Some(sb)) if sa != sb => sa.cmp(&sb),
                        _ => a.0.cmp(&b.0),
                    });
                    let list = self
                        .approvals_by_env_thread
                        .entry((env_id.to_owned(), tid.clone()))
                        .or_default();
                    for (_, _, line_obj) in &indexed {
                        apply_approval_log_line(list, &tid, line_obj, can_operate);
                    }
                    let deliveries = self.deliveries(env_id, raw_tid);
                    for (_, _, line_obj) in indexed {
                        deliveries.apply_line(line_obj)?;
                    }
                    true
                } else {
                    false
                }
            }
            "request.opened" | "request_opened" => {
                if let Some(raw_tid) = obj
                    .get("threadId")
                    .or_else(|| obj.get("thread_id"))
                    .and_then(Value::as_str)
                {
                    let tid = normalize_raw_thread_id(raw_tid);
                    let can_operate = self.hosts.get(env_id).is_some_and(|h| h.can_operate);
                    if let Some(card) = decode_approval_card(&tid, obj, can_operate) {
                        let list = self
                            .approvals_by_env_thread
                            .entry((env_id.to_owned(), tid))
                            .or_default();
                        if let Some(existing) =
                            list.iter_mut().find(|c| c.request_id == card.request_id)
                        {
                            *existing = card;
                        } else {
                            list.push(card);
                        }
                    }
                    true
                } else {
                    false
                }
            }
            "request.resolved" | "request_resolved" => {
                let req_id = obj
                    .get("requestId")
                    .or_else(|| obj.get("request_id"))
                    .or_else(|| obj.get("id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(rid) = req_id {
                    if let Some(raw_tid) = obj
                        .get("threadId")
                        .or_else(|| obj.get("thread_id"))
                        .and_then(Value::as_str)
                    {
                        let tid = normalize_raw_thread_id(raw_tid);
                        if let Some(list) = self
                            .approvals_by_env_thread
                            .get_mut(&(env_id.to_owned(), tid))
                        {
                            list.retain(|c| c.request_id != rid);
                        }
                    } else {
                        for ((e, _), list) in &mut self.approvals_by_env_thread {
                            if e == env_id {
                                list.retain(|c| c.request_id != rid);
                            }
                        }
                    }
                    true
                } else {
                    false
                }
            }
            "error" => {
                // Only record a roster sync error when `subId` explicitly matches the active
                // cards subscription; unrelated RPC/topic errors must never disrupt bot sync.
                let env = self.env_states.entry(env_id.to_owned()).or_default();
                let matches_cards_sub = match (env.cards_sub_id.as_deref(), sub_id.as_deref()) {
                    (Some(active), Some(incoming)) => active == incoming,
                    _ => false,
                };
                if matches_cards_sub && !env.bots_snapshot_ready {
                    let msg = obj
                        .get("message")
                        .or_else(|| obj.get("error"))
                        .and_then(Value::as_str)
                        .unwrap_or("Could not sync bots.");
                    env.error = Some(msg.to_owned());
                    true
                } else {
                    false
                }
            }
            _ => false,
        };

        let (bots_snapshot_ready, live_bot_count) =
            self.env_states.get(env_id).map_or((false, 0), |s| {
                (
                    s.bots_snapshot_ready,
                    i32::try_from(s.live_bots.len()).unwrap_or(i32::MAX),
                )
            });

        Ok(BotFrameIngestOutcome {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            environment_id: env_id.to_owned(),
            frame_type,
            handled,
            bots_snapshot_ready,
            live_bot_count,
            is_bots_syncing: self.is_bots_syncing(env_id),
        })
    }

    /// Applies the host's `bot_chat_tab` command result (`{ botId, threadId, bot }`), updating
    /// the bot profile and resolving the next active chat tab cleanly.
    pub fn apply_bot_chat_tab_response_json(
        &mut self,
        environment_id: &str,
        raw_response_json: &str,
        now_ms: i64,
    ) -> Result<BotChatTabsProjection, BotSessionDomainError> {
        let env_id = environment_id.trim();
        if env_id.is_empty() {
            return Err(BotSessionDomainError::InvalidInput {
                field: "environmentId".to_owned(),
                reason: "must not be empty".to_owned(),
            });
        }
        let root: Value = serde_json::from_str(raw_response_json).map_err(|e| {
            BotSessionDomainError::InvalidJson {
                reason: e.to_string(),
            }
        })?;
        let obj = root
            .get("value")
            .and_then(Value::as_object)
            .or_else(|| root.as_object())
            .ok_or_else(|| BotSessionDomainError::InvalidJson {
                reason: "bot_chat_tab response must be a JSON object".to_owned(),
            })?;
        let host_is_remote = self.hosts.get(env_id).is_some_and(|h| h.is_remote_hub);
        let updated_profile = obj
            .get("bot")
            .and_then(|v| parse_bot_profile_value(env_id, v, host_is_remote, None));
        let bot_id = updated_profile
            .as_ref()
            .map(|p| p.bot_id.clone())
            .or_else(|| {
                obj.get("botId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
            .ok_or_else(|| BotSessionDomainError::InvalidInput {
                field: "botId".to_owned(),
                reason: "missing botId in bot_chat_tab response".to_owned(),
            })?;

        if let Some(profile) = updated_profile {
            let is_ready = {
                let env = self.env_states.entry(env_id.to_owned()).or_default();
                if profile.is_archived {
                    env.live_bots.remove(&profile.bot_id);
                } else {
                    env.live_bots.insert(profile.bot_id.clone(), profile);
                }
                env.bots_snapshot_ready
            };
            if is_ready {
                self.sync_cache_after_authoritative_snapshot(env_id, now_ms);
            }
        }

        let profile = self.resolve_profile(env_id, &bot_id).ok_or_else(|| {
            BotSessionDomainError::BotNotFound {
                environment_id: env_id.to_owned(),
                bot_id: bot_id.clone(),
            }
        })?;
        let returned_tid = obj
            .get("threadId")
            .and_then(Value::as_str)
            .map(normalize_raw_thread_id)
            .filter(|s| !s.is_empty());
        let prior_active = self
            .active_tab_by_env_bot
            .get(&(env_id.to_owned(), bot_id.clone()))
            .cloned();
        let candidate = returned_tid.as_deref().or(prior_active.as_deref());
        let projected = project_bot_chat_tabs(&profile, candidate);
        self.active_tab_by_env_bot.insert(
            (env_id.to_owned(), bot_id),
            projected.active_thread_id.clone(),
        );
        Ok(projected)
    }

    /// Parses and stores routines for `environment_id`.
    pub fn ingest_routines_json(
        &mut self,
        environment_id: &str,
        raw_json: &str,
    ) -> Result<Vec<BotRoutineProjection>, BotSessionDomainError> {
        let env_id = environment_id.trim();
        if env_id.is_empty() {
            return Err(BotSessionDomainError::InvalidInput {
                field: "environmentId".to_owned(),
                reason: "must not be empty".to_owned(),
            });
        }
        let (can_operate, can_manage) = self
            .hosts
            .get(env_id)
            .map_or((false, false), |h| (h.can_operate, h.can_manage_routines));
        let parsed = parse_routines_from_json(env_id, raw_json, can_operate, can_manage)?;
        self.routines_by_env
            .insert(env_id.to_owned(), parsed.clone());
        Ok(parsed)
    }

    /// Parses and replaces pending approval cards for `(environment_id, thread_id)` from a
    /// `read_page` / `HostFrame::Page` payload.
    pub fn ingest_thread_page_json(
        &mut self,
        environment_id: &str,
        thread_id: &str,
        raw_page_json: &str,
        can_operate: bool,
    ) -> Result<Vec<BotApprovalCard>, BotSessionDomainError> {
        let env_id = environment_id.trim();
        let tid = normalize_raw_thread_id(thread_id);
        if env_id.is_empty() || tid.is_empty() {
            return Err(BotSessionDomainError::InvalidInput {
                field: "threadId".to_owned(),
                reason: "environmentId and threadId must not be empty".to_owned(),
            });
        }
        let approvals = parse_approvals_from_page_json(&tid, raw_page_json, can_operate)?;
        self.ingest_page_deliveries(env_id, &tid, raw_page_json)?;
        self.approvals_by_env_thread
            .insert((env_id.to_owned(), tid), approvals.clone());
        Ok(approvals)
    }

    /// Selects an active chat tab for `(environment_id, bot_id)`. If `thread_id` is closed or
    /// unknown, active thread deterministically resolves back to the bot's `session_thread_id`.
    pub fn select_chat_tab(
        &mut self,
        environment_id: &str,
        bot_id: &str,
        thread_id: &str,
    ) -> Result<BotChatTabsProjection, BotSessionDomainError> {
        let env_id = environment_id.trim();
        let bid = bot_id.trim();
        let profile = self.resolve_profile(env_id, bid).ok_or_else(|| {
            BotSessionDomainError::BotNotFound {
                environment_id: env_id.to_owned(),
                bot_id: bid.to_owned(),
            }
        })?;
        let projected = project_bot_chat_tabs(&profile, Some(thread_id));
        self.active_tab_by_env_bot.insert(
            (env_id.to_owned(), bid.to_owned()),
            projected.active_thread_id.clone(),
        );
        Ok(projected)
    }
}
