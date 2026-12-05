//! Host-owned timer for durable usage-limit recovery intents.
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use goat2_contracts::{SettledOverride, ThreadCard, ThreadId, ThreadStatus};
use tokio::sync::broadcast;

use super::{Host, Inner};
use crate::api::CardUpdate;
use crate::thread_actions::rules::{now_ms, parse_ms};

// Recheck wall time after sleep: monotonic clocks may pause while the machine sleeps.
const RECHECK: Duration = Duration::from_secs(30);

fn deadline(card: &ThreadCard) -> Option<i64> {
    let recovery = card.limit_recovery.as_ref()?;
    if !recovery.auto_resume
        || card.archived_at.is_some()
        || card.settled_override == Some(SettledOverride::Settled)
        || card.status != ThreadStatus::Failed
        || card.active_run_id.is_some()
        || card.needs_you.is_some()
        || card.handoff_pending.is_some()
        || card.goal.as_ref().is_some_and(|goal| {
            matches!(
                goal.status,
                goat2_contracts::ProviderGoalStatus::Active
                    | goat2_contracts::ProviderGoalStatus::UsageLimited
            )
        })
    {
        return None;
    }
    let reset = parse_ms(&recovery.reset_at.as_ref()?.0)?;
    let finished = card.latest_run_completed_at.as_deref().and_then(parse_ms)?;
    if reset <= finished {
        return None;
    }
    match card.snoozed_until.as_deref() {
        Some(until) => Some(reset.max(parse_ms(until)?)),
        None => Some(reset),
    }
}

impl Host {
    /// Attempt all currently due, durable usage-limit recovery intents.
    pub async fn sweep_limit_recovery(&self) {
        let _guard = self.inner.limit_recovery_sweep_lock.lock().await;
        for card in self.inner.store.cards() {
            if deadline(&card).is_some_and(|at| at <= now_ms()) {
                self.deliver_recovery_card(&card).await;
            }
        }
    }

    async fn deliver_recovery_card(&self, card: &ThreadCard) -> bool {
        let Some(current) = self.inner.store.card(&card.id) else {
            return true;
        };
        if current.limit_recovery != card.limit_recovery
            || !deadline(&current).is_some_and(|at| at <= now_ms())
        {
            return true;
        }
        let Some(recovery) = current.limit_recovery else {
            return true;
        };
        match self.deliver_due_limit_recovery(&current.id, recovery).await {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(thread = %current.id, reason = %err.message, "usage limit recovery failed; retrying");
                false
            }
        }
    }
}

pub(super) fn start(host: &Host) {
    let task = tokio::spawn(run(Arc::downgrade(&host.inner)));
    host.track(&task);
}

async fn run(host: Weak<Inner>) {
    let (mut rx, seed) = {
        let Some(inner) = host.upgrade() else { return };
        (inner.cards_tx.subscribe(), inner.store.cards())
    };
    let mut cards: HashMap<ThreadId, Arc<ThreadCard>> = HashMap::new();
    let mut retries: HashMap<ThreadId, (i64, u32)> = HashMap::new();
    let mut seen: HashMap<ThreadId, (u64, u64)> = HashMap::new();
    for card in seed {
        update(&mut cards, &mut retries, &mut seen, Arc::new(card));
    }
    loop {
        let next = cards
            .values()
            .filter_map(|card| {
                deadline(card).map(|at| {
                    retries
                        .get(&card.id)
                        .map_or(at, |(retry, _)| at.max(*retry))
                })
            })
            .min();
        let sleep = next.map(|at| {
            tokio::time::sleep(
                Duration::from_millis(u64::try_from(at.saturating_sub(now_ms())).unwrap_or(0))
                    .min(RECHECK),
            )
        });
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(CardUpdate::Changed(card)) => update(&mut cards, &mut retries, &mut seen, card),
                Ok(CardUpdate::Removed { thread_id, card_seq }) => {
                    if seen.get(&thread_id).is_none_or(|(seq, _)| *seq <= card_seq) {
                        seen.insert(thread_id.clone(), (card_seq, u64::MAX));
                        cards.remove(&thread_id); retries.remove(&thread_id);
                    }
                },
                Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    let Some(inner) = host.upgrade() else { return };
                    cards.clear(); retries.clear(); seen.clear();
                    for card in inner.store.cards() { update(&mut cards, &mut retries, &mut seen, Arc::new(card)); }
                }
                Err(broadcast::error::RecvError::Closed) => return,
                _ => {}
            },
            () = async { sleep.expect("guarded").await }, if sleep.is_some() => {
                let Some(inner) = host.upgrade() else { return };
                let host_ref = Host { inner };
                if host_ref.is_shutting_down() { return; }
                let _guard = host_ref.inner.limit_recovery_sweep_lock.lock().await;
                let now = now_ms();
                let due: Vec<_> = cards.values().filter(|card| deadline(card).is_some_and(|at| at <= now) && retries.get(&card.id).is_none_or(|(at, _)| *at <= now)).cloned().collect();
                for card in due {
                    if host_ref.deliver_recovery_card(&card).await {
                        cards.remove(&card.id); retries.remove(&card.id);
                    } else {
                        let failures = retries.get(&card.id).map_or(1, |(_, n)| n.saturating_add(1));
                        let delay = (1_000_i64 << (failures - 1).min(6)).min(60_000);
                        retries.insert(card.id.clone(), (now_ms().saturating_add(delay), failures));
                    }
                }
            }
        }
    }
}

fn update(
    cards: &mut HashMap<ThreadId, Arc<ThreadCard>>,
    retries: &mut HashMap<ThreadId, (i64, u32)>,
    seen: &mut HashMap<ThreadId, (u64, u64)>,
    card: Arc<ThreadCard>,
) {
    // Unrelated chat updates must not cancel the backoff for an unchanged intent.
    let version = (card.card_seq, card.applied_seq);
    if seen.get(&card.id).is_some_and(|old| *old >= version) {
        return;
    }
    seen.insert(card.id.clone(), version);
    if cards
        .get(&card.id)
        .is_none_or(|old| old.limit_recovery != card.limit_recovery)
    {
        retries.remove(&card.id);
    }
    if deadline(&card).is_some() {
        cards.insert(card.id.clone(), card);
    } else {
        cards.remove(&card.id);
        retries.remove(&card.id);
    }
}
