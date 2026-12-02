use super::state::{Providers, UsageProducer, forget_usage, latest_usage_in};
use crate::core::Host;

impl Providers {
    /// An engine's rate limits ([goat2_engine_api::EngineEvent::ProviderUsage]) for the session's
    /// instance, kept as the latest for that instance and account. A snapshot naming another
    /// instance than the session's is dropped (a driver can only speak for its own account).
    pub fn record_usage(
        &self,
        host: &Host,
        session_instance: Option<&goat2_contracts::ids::ProviderInstanceId>,
        session_epoch: u64,
        producer: UsageProducer,
        mut usage: goat2_contracts::ProviderUsageSnapshot,
    ) {
        // Stale is the host's to say (C5-17): a driver cannot make a live session's usage look
        // ended. Recorded as absent, logged once.
        if usage.status == Some(goat2_contracts::ProviderUsageStatus::Stale) {
            static LOGGED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!("a driver sent rate limits marked stale; recorded as current");
            }
            usage.status = None;
        }
        if session_instance != Some(&usage.provider_instance_id) {
            tracing::debug!("rate limits for another provider instance than the session's dropped");
            return;
        }
        let key = (
            usage.provider_instance_id.to_string(),
            usage.account_id.clone(),
        );
        {
            let mut state = self.state.lock().expect("providers");
            let current = state
                .usage_epochs
                .get(usage.provider_instance_id.as_str())
                .copied()
                .unwrap_or(0);
            if session_epoch != current {
                tracing::debug!(
                    "rate limits from a session older than the instance's account dropped"
                );
                return;
            }
            state.usage_seq += 1;
            let seq = state.usage_seq;
            state.usage.insert(key, (seq, producer, usage));
        }
        self.publish(host);
    }

    /// Record a probe-produced usage snapshot (for example MiniMax Code quota from an ACP registry
    /// probe, or Claude/Antigravity/Grok via `probe_instance_full`). Uses the `epoch` captured
    /// before the probe started, verifies the instance is still present and enabled, and applies
    /// GOAT v1 `resolveUsageLimitsAfterProbe` (`packages/provider-core/src/server/usageLimits.ts:94-110`):
    /// - A transient `Unavailable` probe never overwrites a previously good snapshot in the same epoch.
    /// - A probe whose `checked_at` is strictly older than an existing non-unavailable snapshot in the
    ///   same epoch never overwrites the fresher snapshot.
    pub fn record_probe_usage(
        &self,
        host: &Host,
        epoch: u64,
        mut usage: goat2_contracts::ProviderUsageSnapshot,
    ) {
        use goat2_contracts::ProviderUsageStatus;
        if usage.status == Some(ProviderUsageStatus::Stale) {
            static LOGGED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!("a driver sent rate limits marked stale; recorded as current");
            }
            usage.status = None;
        }
        let instance_id = usage.provider_instance_id.clone();
        let incoming_unavailable = usage.status == Some(ProviderUsageStatus::Unavailable);
        let key = (instance_id.to_string(), usage.account_id.clone());
        let recorded = {
            let mut state = self.state.lock().expect("providers");
            let active = state
                .instances
                .iter()
                .any(|i| i.instance_id == instance_id.as_str() && i.enabled);
            if !active {
                tracing::debug!(
                    instance = %instance_id,
                    "probe usage for deleted or disabled provider instance dropped"
                );
                return;
            }
            let current = state
                .usage_epochs
                .get(instance_id.as_str())
                .copied()
                .unwrap_or(0);
            if epoch != current {
                tracing::debug!(
                    "rate limits from a probe older than the instance's account dropped"
                );
                return;
            }
            let existing = state
                .usage
                .iter()
                .filter(|((inst, _), _)| inst == instance_id.as_str())
                .map(|(_, entry)| entry)
                .max_by_key(|(seq, _, _)| *seq)
                .map(|(_, _, snap)| snap);
            if let Some(existing) = existing
                && existing.status != Some(ProviderUsageStatus::Unavailable)
            {
                if incoming_unavailable {
                    tracing::debug!(
                        instance = %instance_id,
                        "transient unavailable probe kept existing good usage snapshot"
                    );
                    return;
                }
                if let (Ok(existing_at), Ok(incoming_at)) = (
                    chrono::DateTime::parse_from_rfc3339(&existing.checked_at),
                    chrono::DateTime::parse_from_rfc3339(&usage.checked_at),
                ) && existing_at > incoming_at
                {
                    tracing::debug!(
                        instance = %instance_id,
                        "older probe usage kept fresher existing usage snapshot"
                    );
                    return;
                }
            }
            state.usage_seq += 1;
            let seq = state.usage_seq;
            state
                .usage
                .insert(key, (seq, UsageProducer::new("__probe__".into(), 0), usage));
            true
        };
        if recorded {
            self.publish(host);
        }
    }

    /// Clear usage recorded for `instance_id` (for example when a MiniMax Code probe reports
    /// `QuotaReading::SignedOut`), honoring the pre-probe `epoch` and active instance check.
    pub fn clear_probe_usage(&self, host: &Host, instance_id: &str, epoch: u64) {
        let removed = {
            let mut state = self.state.lock().expect("providers");
            let active = state
                .instances
                .iter()
                .any(|i| i.instance_id == instance_id && i.enabled);
            let current = state.usage_epochs.get(instance_id).copied().unwrap_or(0);
            if !active || current != epoch {
                return;
            }
            let before = state.usage.len();
            forget_usage(&mut state, instance_id);
            state.usage.len() != before
        };
        if removed {
            self.publish(host);
        }
    }

    /// The session that reported rate limits ended ([Self::record_usage]'s producer): what it
    /// reported last, and nobody reported after it, is shown as stale (C5-17). A newer report
    /// from another session replaces it; a settings or auth change drops it.
    pub fn usage_session_ended(&self, host: &Host, producer: &UsageProducer) {
        let changed = {
            let mut state = self.state.lock().expect("providers");
            let mut changed = false;
            for (_, by, usage) in state.usage.values_mut() {
                if by == producer
                    && usage.status != Some(goat2_contracts::ProviderUsageStatus::Stale)
                {
                    usage.status = Some(goat2_contracts::ProviderUsageStatus::Stale);
                    changed = true;
                }
            }
            changed
        };
        if changed {
            self.publish(host);
        }
    }

    /// The instance's usage epoch now: a session takes it before reading its settings.
    pub fn usage_epoch(&self, instance_id: &str) -> u64 {
        self.state
            .lock()
            .expect("providers")
            .usage_epochs
            .get(instance_id)
            .copied()
            .unwrap_or(0)
    }

    /// The rate limits recorded last for this instance (any account), account id cleared: what
    /// the providers list shows.
    pub fn latest_usage(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::ProviderUsageSnapshot> {
        latest_usage_in(&self.state.lock().expect("providers"), instance_id)
    }
}
