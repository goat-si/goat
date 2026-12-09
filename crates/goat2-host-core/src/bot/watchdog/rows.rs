//! A bot's work rows (`list_bot_work`, `bot_work_changed`) built from the ledger and its
//! workers' cards.

use super::*;

/// The bot's work rows (`list_bot_work`, `bot_work_changed`), oldest first: each ledger entry
/// of the bot with its state read from the ledger and its worker's card (PRD part7/multi-bot
/// "screens"). `no_progress` comes from the watchdog's stall (and leaves on Wait); `waiting_reset`
/// from an open usage-limit request or from the run waiting on a provider usage-limit retry (the
/// in-memory `providerWait`, with `resumeAt` when the provider named its reset time);
/// `waiting_for_you` from any other open request or ask.
pub fn work_rows(host: &Host, bot_id: &BotId) -> Vec<goat2_contracts::BotWorkRow> {
    use goat2_contracts::{BotWorkRow, BotWorkState, RequestKind};
    let entries: Vec<work_ledger::WorkEntry> = work_ledger::with(host, |l| {
        l.entries
            .iter()
            .filter(|e| &e.bot_id == bot_id)
            .cloned()
            .collect()
    });
    let here = crate::api::WsHost::this_machine(host).map(|m| m.name);
    entries
        .into_iter()
        .map(|e| {
            let card = e.thread_id.as_ref().and_then(|t| host.store().card(t));
            let (state, since_ms, since_text, resume_at) = match e.state {
                WorkState::Queued => (BotWorkState::Queued, e.requested_at_ms, None, None),
                WorkState::Ended => (
                    BotWorkState::Done,
                    e.ended_at_ms.unwrap_or(e.last_progress_at_ms),
                    None,
                    None,
                ),
                WorkState::Running if e.stall_alerted && !e.stall_waited => {
                    (BotWorkState::NoProgress, e.last_progress_at_ms, None, None)
                }
                WorkState::Running => {
                    let needs = card.as_ref().and_then(|c| c.needs_you.as_ref());
                    let started = e.started_at_ms.unwrap_or(e.requested_at_ms);
                    match needs {
                        Some(n) if n.kind == RequestKind::UsageLimit => {
                            let wait = e.thread_id.as_ref().and_then(|t| usage_limit_wait(host, t));
                            let req_info = e
                                .thread_id
                                .as_ref()
                                .and_then(|t| usage_limit_request_info(host, t));
                            let since = wait
                                .as_ref()
                                .map(|w| w.since.0.clone())
                                .or_else(|| {
                                    req_info.as_ref().and_then(|(opened, _)| opened.clone())
                                })
                                .or_else(|| card.as_ref().and_then(|c| c.needs_you_at.clone()));
                            let resume_at = wait
                                .and_then(|w| w.failure)
                                .and_then(|f| f.reset_at.flatten())
                                .or_else(|| req_info.and_then(|(_, expires)| expires));
                            (BotWorkState::WaitingReset, started, since, resume_at)
                        }
                        Some(_) => (
                            BotWorkState::WaitingForYou,
                            started,
                            card.as_ref().and_then(|c| c.needs_you_at.clone()),
                            None,
                        ),
                        None if !e.asks.is_empty() => {
                            let opened = e.asks.values().map(|a| a.opened_at_ms).min();
                            (
                                BotWorkState::WaitingForYou,
                                opened.unwrap_or(started),
                                None,
                                None,
                            )
                        }
                        None => {
                            match e.thread_id.as_ref().and_then(|t| usage_limit_wait(host, t)) {
                                Some(wait) => (
                                    BotWorkState::WaitingReset,
                                    started,
                                    Some(wait.since.0),
                                    wait.failure.and_then(|f| f.reset_at.flatten()),
                                ),
                                None if e.waiting_usage_limit => {
                                    let req_info = e
                                        .thread_id
                                        .as_ref()
                                        .and_then(|t| usage_limit_request_info(host, t));
                                    (
                                        BotWorkState::WaitingReset,
                                        started,
                                        req_info.as_ref().and_then(|(opened, _)| opened.clone()),
                                        req_info.and_then(|(_, expires)| expires),
                                    )
                                }
                                None => (BotWorkState::Working, started, None, None),
                            }
                        }
                    }
                }
            };
            BotWorkRow {
                work_key: e.work_key.clone(),
                thread_id: e.thread_id.clone(),
                title: card
                    .as_ref()
                    .map(|c| c.title.clone())
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| e.work_key.clone()),
                state,
                since: since_text.unwrap_or_else(|| activity_text(since_ms)),
                machine: card
                    .as_ref()
                    .and_then(|c| c.machine.as_ref().map(|m| m.name.clone()))
                    .or_else(|| e.target_machine.clone())
                    .or_else(|| here.clone()),
                resume_at,
                deliverables: None,
            }
        })
        .collect()
}

/// True when `card` holds an open `RequestKind::UsageLimit` request (either as its newest
/// `needs_you` or underneath another open request in its fold).
pub(super) fn has_open_usage_limit(host: &Host, card: &ThreadCard) -> bool {
    let Some(needs) = card.needs_you.as_ref() else {
        return false;
    };
    if needs.kind == goat2_contracts::RequestKind::UsageLimit {
        return true;
    }
    host.store().fold(&card.id).is_some_and(|fold| {
        fold.open_requests
            .iter()
            .any(|r| r.kind == goat2_contracts::RequestKind::UsageLimit)
    })
}

/// `(opened_at, expires_at)` of the active `RequestKind::UsageLimit` request on `thread`, if any.
fn usage_limit_request_info(
    host: &Host,
    thread: &ThreadId,
) -> Option<(Option<String>, Option<String>)> {
    let fold = host.store().fold(thread)?;
    let req = crate::core::actor::usage_limit::active_usage_limit_request(&fold.open_requests)?;
    Some((req.opened_at.clone(), req.expires_at.clone()))
}

/// The worker's run waits on a provider usage limit the engine is retrying (or the host gave up
/// on): the in-memory [goat2_contracts::ProviderWait] served on its card as `providerWait`.
fn usage_limit_wait(host: &Host, thread: &ThreadId) -> Option<goat2_contracts::ProviderWait> {
    use goat2_contracts::{ProviderFailureClass, ProviderWaitState};
    host.runtime_of(thread)?.provider_wait.filter(|wait| {
        matches!(
            wait.state,
            ProviderWaitState::Retrying | ProviderWaitState::Exhausted
        ) && wait
            .failure
            .as_ref()
            .is_some_and(|f| f.class == ProviderFailureClass::UsageLimit)
    })
}

/// Send `bot_work_changed` for every bot whose rows differ from the ones last sent (a bot whose
/// work left the ledger gets its empty list once).
pub(crate) fn publish_rows(host: &Host) {
    let mut bots: std::collections::BTreeSet<BotId> = work_ledger::with(host, |l| {
        l.entries.iter().map(|e| e.bot_id.clone()).collect()
    });
    let mut sent = host
        .inner
        .bot
        .state()
        .work_rows_sent
        .lock()
        .expect("work rows");
    bots.extend(sent.keys().cloned());
    for bot in bots {
        let rows = work_rows(host, &bot);
        if sent.get(&bot) == Some(&rows) {
            continue;
        }
        if rows.is_empty() {
            sent.remove(&bot);
        } else {
            sent.insert(bot.clone(), rows.clone());
        }
        let _ = host
            .inner
            .cards_tx
            .send(crate::api::CardUpdate::BotWorkChanged {
                bot_id: bot,
                rows: std::sync::Arc::new(rows),
            });
    }
}
