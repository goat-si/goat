//! The bot waits poller: each due wait is probed, a matched or expired one fires, and its wake
//! is delivered to the bot's thread with retries.

use super::*;

pub(super) const LOCAL_POLL_MS: u64 = 5_000;
pub(super) const URL_POLL_BASE_MS: u64 = 60_000;
pub(super) const URL_BACKOFF_MAX_MS: u64 = 900_000;
pub(super) const MAX_CONCURRENT_URL_PROBES: usize = 4;
pub(super) const MAX_PENDING_WAKES: usize = 200;
pub(super) const WAKE_RETRY_MIN_MS: u64 = 30_000;
pub(super) const WAKE_RETRY_MAX_MS: u64 = 1_800_000;

pub(super) type Now = chrono::DateTime<chrono::Utc>;

pub(super) fn due(when: &str, now: Now) -> bool {
    chrono::DateTime::parse_from_rfc3339(when).is_ok_and(|date| date <= now)
}

pub(super) fn persist_mutation(host: &Host, state: &mut WaitsState, before: WaitsState) -> bool {
    match save(&host.options().data_dir.join("bot-waits.json"), state) {
        Ok(()) => true,
        Err(err) => {
            *state = before;
            tracing::warn!(target: "goat2_host_core::bot::waits::poll", %err, "bot waits could not be saved");
            false
        }
    }
}

pub(super) fn fire(host: &Host, id: &str, reason: &str, now: Now) {
    let mut state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(index) = state.entries.iter().position(|entry| entry.wait_id == id) else {
        return;
    };
    let before = state.clone();
    if state.pending.len() >= MAX_PENDING_WAKES {
        if state.entries[index].fired_reason.is_none() {
            state.entries[index].fired_reason = Some(reason.into());
            state.entries[index].fired_at = Some(now.to_rfc3339());
        }
        state.entries[index].last_error = Some("wake outbox full".into());
        persist_mutation(host, &mut state, before);
        return;
    }
    let entry = state.entries.remove(index);
    let fired_reason = entry.fired_reason.clone().unwrap_or_else(|| reason.into());
    let fired_at = entry.fired_at.clone().unwrap_or_else(|| now.to_rfc3339());
    let safe_target: String = target(&entry.condition)
        .chars()
        .filter(|ch| !ch.is_control())
        .take(160)
        .collect();
    state.pending.push(PendingWake {
        wait_id: entry.wait_id,
        bot_id: entry.bot_id,
        thread: entry.thread,
        reason: fired_reason,
        kind: condition_kind(&entry.condition).into(),
        target: safe_target,
        label: entry.label,
        attempts: 0,
        next_attempt_at: now.to_rfc3339(),
        fired_at: Some(fired_at),
        legacy_identity: None,
    });
    persist_mutation(host, &mut state, before);
}

pub(super) async fn poll_entry(
    host: &Host,
    entry: WaitEntry,
    now: Now,
    semaphore: std::sync::Arc<tokio::sync::Semaphore>,
    policy: super::super::waits_ssrf::SsrfPolicy,
) {
    use super::super::waits_ssrf::FetchOutcome;
    if entry.fired_reason.is_some() {
        return;
    }
    if due(&entry.expires_at, now) {
        fire(host, &entry.wait_id, "expired", now);
        return;
    }
    if !due(&entry.next_poll_at, now) {
        return;
    }
    match &entry.condition {
        WaitCondition::UrlContains { url, text } | WaitCondition::UrlMissing { url, text } => {
            let Ok(_permit) = semaphore.acquire().await else {
                return;
            };
            let result = super::super::waits_ssrf::fetch(url, policy).await;
            match result {
                FetchOutcome::Blocked { .. } => fire(host, &entry.wait_id, "ssrf_blocked", now),
                FetchOutcome::Ok {
                    body, truncated, ..
                } => {
                    let found = body.contains(text);
                    let matched = match &entry.condition {
                        WaitCondition::UrlContains { .. } => found,
                        WaitCondition::UrlMissing { .. } => !found && !truncated && entry.saw_text,
                        _ => false,
                    };
                    if matched {
                        fire(host, &entry.wait_id, "matched", now);
                        return;
                    }
                    let mut state = host
                        .bot_services()
                        .waits
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let Some(index) = state
                        .entries
                        .iter()
                        .position(|e| e.wait_id == entry.wait_id)
                    else {
                        return;
                    };
                    let before = state.clone();
                    let current = &mut state.entries[index];
                    if matches!(entry.condition, WaitCondition::UrlMissing { .. }) && found {
                        current.saw_text = true;
                    }
                    current.backoff_ms = URL_POLL_BASE_MS;
                    current.last_error = None;
                    current.next_poll_at = (now
                        + chrono::Duration::milliseconds(URL_POLL_BASE_MS as i64))
                    .to_rfc3339();
                    persist_mutation(host, &mut state, before);
                }
                FetchOutcome::Http {
                    status,
                    retry_after,
                } => update_url_error(
                    host,
                    &entry.wait_id,
                    now,
                    format!("HTTP {status}"),
                    retry_after,
                ),
                FetchOutcome::Network { error } => {
                    update_url_error(host, &entry.wait_id, now, error, None)
                }
            }
        }
        _ => {
            let result = probe(host, policy, &entry.condition, &entry.thread, true).await;
            let matched = match &entry.condition {
                WaitCondition::FileChanged { .. } => result
                    .fingerprint
                    .as_ref()
                    .zip(entry.baseline.as_ref())
                    .is_some_and(|(current, baseline)| current != baseline),
                WaitCondition::ProcessGone { .. } => {
                    result.error.is_none()
                        && process_is_gone(entry.process_start_id, result.start_id)
                }
                _ => result.satisfied,
            };
            if matched {
                fire(host, &entry.wait_id, "matched", now);
                return;
            }
            let mut state = host
                .bot_services()
                .waits
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(index) = state
                .entries
                .iter()
                .position(|e| e.wait_id == entry.wait_id)
            else {
                return;
            };
            let before = state.clone();
            state.entries[index].last_error = result.error.map(|e| e.chars().take(200).collect());
            state.entries[index].next_poll_at =
                (now + chrono::Duration::milliseconds(LOCAL_POLL_MS as i64)).to_rfc3339();
            persist_mutation(host, &mut state, before);
        }
    }
}

pub(super) fn update_url_error(
    host: &Host,
    id: &str,
    now: Now,
    reason: String,
    retry_after: Option<std::time::Duration>,
) {
    let mut state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(index) = state.entries.iter().position(|entry| entry.wait_id == id) else {
        return;
    };
    let before = state.clone();
    let entry = &mut state.entries[index];
    let retry = retry_after
        .map(|d| d.as_millis().min(u128::from(URL_BACKOFF_MAX_MS)) as u64)
        .unwrap_or(0)
        .clamp(0, URL_BACKOFF_MAX_MS);
    let next = if entry.backoff_ms == 0 {
        URL_POLL_BASE_MS
    } else {
        entry.backoff_ms.saturating_mul(2).min(URL_BACKOFF_MAX_MS)
    }
    .max(if retry > 0 {
        retry.max(URL_POLL_BASE_MS)
    } else {
        0
    });
    entry.backoff_ms = next;
    entry.last_error = Some(reason.chars().take(160).collect());
    entry.next_poll_at = (now + chrono::Duration::milliseconds(next as i64)).to_rfc3339();
    persist_mutation(host, &mut state, before);
}

pub(super) async fn deliver(host: &Host, wake: PendingWake, now: Now) {
    use crate::core::actor::{Msg, NewInput};
    use goat2_contracts::{InputMode, InputSource};
    let thread = wake.effective_thread();
    let bot_id = wake.effective_bot_id();
    let wait_id = wake.effective_wait_id();
    let reason = wake.effective_reason();
    if host.store().card(&thread).is_none()
        || host
            .bot(&bot_id)
            .is_none_or(|bot| bot.archived_at.is_some())
    {
        tracing::info!(target: "goat2_host_core::bot::waits::poll", wait_id = %wake.wait_id, "retaining wait wake for missing thread or archived bot");
        settle_wake(host, &wake, now, false);
        return;
    }
    let fence = host.fence_lock(&thread).lock_owned().await;
    #[cfg(test)]
    let refused = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .fence_refused;
    #[cfg(not(test))]
    let refused = false;
    let allowed = if refused {
        false
    } else {
        super::super::output_allowed(host, &thread).await.is_ok()
    };
    let success = if allowed && wake_fence_valid(host, &thread) {
        let request_id = format!("bot-wait:{wait_id}:{reason}");
        let fence_key = (thread.clone(), request_id.clone());
        let slot: WakeFence = std::sync::Arc::new(std::sync::Mutex::new(Some(fence)));
        let inserted = {
            let mut fences = host
                .bot_services()
                .wait_wake_fences
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let std::collections::hash_map::Entry::Vacant(entry) =
                fences.entry(fence_key.clone())
            {
                entry.insert(slot.clone());
                true
            } else {
                false
            }
        };
        let lease = inserted.then(|| WakeFenceLease {
            host: host.clone(),
            request: fence_key,
            slot: slot.clone(),
        });
        let input = NewInput {
            caller_run: None,
            from: InputSource::System,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: wake_message(&wake),
            attachments: Vec::new(),
            context_records: Vec::new(),
            mode: Some(InputMode::Followup),
            client_request_id: request_id.clone(),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
            quoted_message: None,
            trigger: None,
        };
        let accepted = if inserted {
            #[cfg(test)]
            {
                let hook = host
                    .bot_services()
                    .waits
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .wake_send_hook
                    .take();
                if let Some(hook) = hook {
                    hook(host, &thread);
                }
            }
            matches!(
                tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    crate::core::commands::ask(host, &thread, |tx| Msg::Input(input, tx))
                )
                .await,
                Ok(Ok(_))
            )
        } else {
            false
        };
        // If the actor has not claimed the fence, release it so an earlier actor message can
        // finish. A claimed fence stays with the actor until acceptance or refusal is complete.
        drop(lease);
        accepted
    } else {
        false
    };
    settle_wake(host, &wake, now, success);
}

pub(super) fn settle_wake(host: &Host, wake: &PendingWake, now: Now, success: bool) {
    let mut state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(index) = state.pending.iter().position(|w| {
        w.effective_wait_id() == wake.effective_wait_id()
            && w.effective_bot_id() == wake.effective_bot_id()
            && w.effective_thread() == wake.effective_thread()
            && w.effective_reason() == wake.effective_reason()
    }) else {
        return;
    };
    let before = state.clone();
    if success {
        state.pending.remove(index);
    } else {
        let current = &mut state.pending[index];
        current.attempts = current.attempts.saturating_add(1);
        let delay = WAKE_RETRY_MIN_MS
            .saturating_mul(
                1u64.checked_shl(current.attempts.min(63))
                    .unwrap_or(u64::MAX),
            )
            .min(WAKE_RETRY_MAX_MS);
        current.next_attempt_at = (now + chrono::Duration::milliseconds(delay as i64)).to_rfc3339();
    }
    persist_mutation(host, &mut state, before);
}

pub(crate) async fn tick_once(host: &Host, now: Now) {
    use futures_util::future::join_all;
    let _tick = host.bot_services().waits_tick.lock().await;
    let (mut entries, policy) = {
        let state = host
            .bot_services()
            .waits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.loaded {
            return;
        }
        #[cfg(test)]
        let policy = if state.allow_loopback {
            super::super::waits_ssrf::SsrfPolicy::AllowLoopbackForTests
        } else {
            super::super::waits_ssrf::SsrfPolicy::Strict
        };
        #[cfg(not(test))]
        let policy = super::super::waits_ssrf::SsrfPolicy::Strict;
        (state.entries.clone(), policy)
    };
    entries.sort_by_key(|entry| {
        let at = entry
            .fired_at
            .as_deref()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
        (at.is_none(), at)
    });
    for entry in &entries {
        if let Some(reason) = &entry.fired_reason {
            fire(host, &entry.wait_id, reason, now);
        }
    }
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_URL_PROBES));
    join_all(
        entries
            .into_iter()
            .map(|entry| poll_entry(host, entry, now, semaphore.clone(), policy)),
    )
    .await;
    let wakes = {
        host.bot_services()
            .waits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending
            .iter()
            .filter(|wake| due(&wake.next_attempt_at, now))
            .cloned()
            .collect::<Vec<_>>()
    };
    for wake in wakes {
        deliver(host, wake, now).await;
    }
}
